//! Runs the built `withings` binary in an isolated environment, against a
//! wiremock server that speaks Withings' envelope and form protocol.

#![allow(dead_code)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::{Match, Request, ResponseTemplate};

/// Every run must finish within this time, or the test fails.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(30);

/// "Now" for every run: 2026-12-06 12:00 in Tokyo, so today is 2026-12-06.
pub const NOW: &str = "2026-12-06T03:00:00Z";
pub const TZ: &str = "Asia/Tokyo";

pub const CLIENT_ID: &str = "test-client-id";
pub const CLIENT_SECRET: &str = "test-client-secret-value";
pub const STORED_ACCESS: &str = "stored-access-token-value";
pub const STORED_REFRESH: &str = "stored-refresh-token-value";
pub const NEW_ACCESS: &str = "new-access-token-value";
pub const NEW_REFRESH: &str = "new-refresh-token-value";
pub const USERID: &str = "4242";

/// Secrets that must never appear in any output.
pub const SECRETS: [&str; 5] = [
    CLIENT_SECRET,
    STORED_ACCESS,
    STORED_REFRESH,
    NEW_ACCESS,
    NEW_REFRESH,
];

/// A temporary home: `XDG_CONFIG_HOME` and `HOME` point inside it.
pub struct Sandbox {
    _root: tempfile::TempDir,
    pub config_home: PathBuf,
    pub home: PathBuf,
    env: Vec<(String, String)>,
}

impl Sandbox {
    /// A clean environment that points every Withings URL at `mock_uri`,
    /// pins the clock and the time zone, and keeps `login` from opening a
    /// browser.
    pub fn new(mock_uri: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let config_home = root.path().join("config");
        let home = root.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env = vec![
            ("XDG_CONFIG_HOME", config_home.to_str().unwrap().to_owned()),
            ("HOME", home.to_str().unwrap().to_owned()),
            ("TZ", TZ.to_owned()),
            ("WITHINGS_NOW", NOW.to_owned()),
            ("WITHINGS_NO_BROWSER", "1".to_owned()),
            ("WITHINGS_API_BASE_URL", mock_uri.to_owned()),
            (
                "WITHINGS_AUTHORIZE_URL",
                format!("{mock_uri}/oauth2_user/authorize2"),
            ),
            ("WITHINGS_TOKEN_URL", format!("{mock_uri}/v2/oauth2")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        Self {
            _root: root,
            config_home,
            home,
            env,
        }
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.to_owned(), value.to_owned()));
        self
    }

    /// Sets the application's credentials through the environment.
    pub fn with_app(self) -> Self {
        self.env("WITHINGS_CLIENT_ID", CLIENT_ID)
            .env("WITHINGS_CLIENT_SECRET", CLIENT_SECRET)
    }

    pub fn config_dir(&self) -> PathBuf {
        self.config_home.join("withings")
    }

    pub fn token_file(&self) -> PathBuf {
        self.config_dir().join("tokens.json")
    }

    pub fn lock_file(&self) -> PathBuf {
        self.config_dir().join("tokens.json.lock")
    }

    fn write_tokens(&self, text: &str) {
        std::fs::create_dir_all(self.config_dir()).unwrap();
        std::fs::write(self.token_file(), text).unwrap();
    }

    /// Stores tokens as `withings login` does now.
    pub fn store_tokens(&self, access: &str, refresh: &str, expires_at: &str) {
        self.write_tokens(&format!(
            r#"{{"userid":"{USERID}","access_token":"{access}","refresh_token":"{refresh}","expires_at":"{expires_at}","scope":"user.info,user.metrics,user.activity"}}"#
        ));
    }

    pub fn store_valid_tokens(&self) {
        self.store_tokens(STORED_ACCESS, STORED_REFRESH, "2099-01-01T00:00:00Z");
    }

    /// Stores tokens exactly as the CLI did before it used the library:
    /// `serde_json::to_string_pretty` of `{userid: String, access_token,
    /// refresh_token, expires_at: i64}` (Unix seconds), no trailing newline.
    pub fn store_old_tokens(&self, access: &str, refresh: &str, expires_at: i64) {
        self.write_tokens(&format!(
            "{{\n  \"userid\": \"{USERID}\",\n  \"access_token\": \"{access}\",\n  \"refresh_token\": \"{refresh}\",\n  \"expires_at\": {expires_at}\n}}"
        ));
    }

    pub fn stored_tokens(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.token_file()).unwrap()).unwrap()
    }

    pub fn spawn(&self, args: &[&str]) -> Running {
        self.spawn_with(args, false)
    }

    /// Spawns with stdout closed right away, as `| head` does after reading.
    pub fn spawn_with_closed_stdout(&self, args: &[&str]) -> Running {
        self.spawn_with(args, true)
    }

    fn spawn_with(&self, args: &[&str], close_stdout: bool) -> Running {
        let mut child = Command::new(env!("CARGO_BIN_EXE_withings"))
            .args(args)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, stderr_lines) = mpsc::channel();
        let stderr_thread = thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let stdout_thread = if close_stdout {
            drop(stdout);
            None
        } else {
            Some(thread::spawn(move || {
                let mut text = String::new();
                let mut stdout = stdout;
                stdout.read_to_string(&mut text).unwrap();
                text
            }))
        };
        Running {
            child,
            stdin,
            stderr_lines,
            seen_stderr: Vec::new(),
            stderr_thread: Some(stderr_thread),
            stdout_thread,
            started: Instant::now(),
        }
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.spawn(args).finish()
    }

    pub fn run_with_stdin(&self, args: &[&str], stdin: &str) -> Output {
        let mut running = self.spawn(args);
        running.write_stdin(stdin);
        running.finish()
    }
}

pub struct Running {
    child: Child,
    stdin: Option<ChildStdin>,
    stderr_lines: Receiver<String>,
    seen_stderr: Vec<String>,
    stderr_thread: Option<JoinHandle<()>>,
    stdout_thread: Option<JoinHandle<String>>,
    started: Instant,
}

impl Running {
    pub fn write_stdin(&mut self, text: &str) {
        let mut stdin = self.stdin.take().expect("stdin was already written");
        stdin.write_all(text.as_bytes()).unwrap();
    }

    /// Waits for a stderr line containing `needle` and returns it.
    pub fn wait_for_stderr(&mut self, needle: &str) -> String {
        loop {
            let left = RUN_TIMEOUT.saturating_sub(self.started.elapsed());
            match self.stderr_lines.recv_timeout(left) {
                Ok(line) => {
                    self.seen_stderr.push(line.clone());
                    if line.contains(needle) {
                        return line;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.child.kill();
                    panic!(
                        "timed out waiting for {needle:?}; stderr: {:?}",
                        self.seen_stderr
                    );
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!(
                        "withings exited before printing {needle:?}; stderr: {:?}",
                        self.seen_stderr
                    );
                }
            }
        }
    }

    pub fn finish(mut self) -> Output {
        drop(self.stdin.take());
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if self.started.elapsed() > RUN_TIMEOUT {
                let _ = self.child.kill();
                panic!("withings did not finish within {RUN_TIMEOUT:?}");
            }
            thread::sleep(Duration::from_millis(10));
        };
        self.stderr_thread.take().unwrap().join().unwrap();
        let mut stderr = std::mem::take(&mut self.seen_stderr);
        stderr.extend(self.stderr_lines.try_iter());
        let stdout = self
            .stdout_thread
            .take()
            .map(|t| t.join().unwrap())
            .unwrap_or_default();
        let output = Output {
            status,
            stdout,
            stderr: stderr.iter().map(|l| format!("{l}\n")).collect(),
        };
        output.assert_no_secrets(&[]);
        output
    }
}

#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn code(&self) -> Option<i32> {
        self.status.code()
    }

    pub fn assert_success(&self) -> &Self {
        assert_eq!(self.code(), Some(0), "{self:#?}");
        self
    }

    pub fn assert_failure(&self, code: i32, stderr_contains: &str) -> &Self {
        assert_eq!(self.code(), Some(code), "{self:#?}");
        assert!(
            self.stderr.contains(stderr_contains),
            "stderr lacks {stderr_contains:?}: {self:#?}"
        );
        assert!(
            self.stderr.starts_with("withings: ") || self.stderr.contains("\nwithings: "),
            "{self:#?}"
        );
        self
    }

    /// Fails if a known secret, or one of `extra`, appears in stdout or stderr.
    pub fn assert_no_secrets(&self, extra: &[&str]) {
        for secret in SECRETS.iter().chain(extra) {
            assert!(
                !self.stdout.contains(secret) && !self.stderr.contains(secret),
                "secret {secret:?} leaked: {self:#?}"
            );
        }
    }
}

pub fn file_mode(path: &Path) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        0o600
    }
}

/// A successful Withings envelope around `body`.
pub fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"status": 0, "body": body}))
}

/// A failed Withings envelope: HTTP 200 with a non-zero status.
pub fn failed(status: i64, error: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"status": status, "error": error}))
}

/// The token endpoint's answer to a code exchange or a refresh.
pub fn token_response(access: &str, refresh: &str) -> ResponseTemplate {
    ok(json!({
        "userid": USERID.parse::<i64>().unwrap(),
        "access_token": access,
        "refresh_token": refresh,
        "expires_in": 10800,
        "scope": "user.info,user.metrics,user.activity",
        "csrf_token": "fake-csrf",
        "token_type": "Bearer",
    }))
}

pub fn bearer(token: &str) -> wiremock::matchers::HeaderExactMatcher {
    wiremock::matchers::header("authorization", format!("Bearer {token}").as_str())
}

/// Decodes an `application/x-www-form-urlencoded` body, keeping the order.
pub fn parse_form(body: &[u8]) -> Vec<(String, String)> {
    let text = std::str::from_utf8(body).unwrap_or("");
    if text.is_empty() {
        return Vec::new();
    }
    text.split('&')
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(k), decode(v))
        })
        .collect()
}

fn decode(part: &str) -> String {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

/// Matches a request whose form is exactly `pairs`, in this order.
pub struct FormIs(pub Vec<(String, String)>);

impl FormIs {
    pub fn new(pairs: &[(&str, &str)]) -> Self {
        Self(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }
}

impl Match for FormIs {
    fn matches(&self, request: &Request) -> bool {
        parse_form(&request.body) == self.0
    }
}

/// Matches a request whose form has `key=value`.
pub struct FormHas(pub &'static str, pub String);

impl Match for FormHas {
    fn matches(&self, request: &Request) -> bool {
        parse_form(&request.body)
            .iter()
            .any(|(k, v)| k == self.0 && *v == self.1)
    }
}

pub fn form_has(key: &'static str, value: &str) -> FormHas {
    FormHas(key, value.to_owned())
}

/// The forms of the requests the server received, in order.
pub async fn received_forms(server: &wiremock::MockServer) -> Vec<(String, Vec<(String, String)>)> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| (r.url.path().to_owned(), parse_form(&r.body)))
        .collect()
}
