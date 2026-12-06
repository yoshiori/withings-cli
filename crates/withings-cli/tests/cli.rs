//! End-to-end tests: the built binary against a wiremock server, with
//! `XDG_CONFIG_HOME` and `HOME` in a temporary directory, the clock pinned
//! to 2026-12-06 12:00 in Tokyo.

mod common;

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const EMPTY_PAGE: &str = r#"{"series": [], "more": false, "offset": 0}"#;

fn empty_page() -> Value {
    serde_json::from_str(EMPTY_PAGE).unwrap()
}

async fn logged_in(server: &MockServer) -> Sandbox {
    let sandbox = Sandbox::new(&server.uri()).with_app();
    sandbox.store_valid_tokens();
    sandbox
}

// ---- Days and request forms ----

#[tokio::test]
async fn daily_lists_default_to_the_last_7_days_ending_today() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/sleep"))
        .and(FormIs::new(&[
            ("action", "getsummary"),
            ("startdateymd", "2026-11-30"),
            ("enddateymd", "2026-12-06"),
        ]))
        .respond_with(ok(empty_page()))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    let output = sandbox.run(&["sleep"]);

    output.assert_success();
    assert_eq!(output.stdout, "");
}

#[tokio::test]
async fn a_given_until_moves_the_default_since_with_it() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(FormIs::new(&[
            ("action", "getworkouts"),
            ("startdateymd", "2026-11-04"),
            ("enddateymd", "2026-11-10"),
            ("data_fields", "calories"),
        ]))
        .respond_with(ok(empty_page()))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    sandbox
        .run(&["workouts", "--until", "2026-11-10", "--fields", "calories"])
        .assert_success();
}

#[tokio::test]
async fn day_by_day_commands_default_to_the_last_7_days_ending_today() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/sleep"))
        .respond_with(ok(json!({"series": []})))
        .expect(7)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    sandbox.run(&["sleep-detail"]).assert_success();

    let forms = received_forms(&server).await;
    // The sleep day 2026-11-30 starts at noon the day before, in Tokyo.
    assert_eq!(
        forms[0].1,
        [
            ("action".to_owned(), "get".to_owned()),
            ("startdate".to_owned(), "1795921200".to_owned()),
            ("enddate".to_owned(), "1796007599".to_owned()),
        ]
    );
    // 2026-12-06 is the last: 2026-12-05T12:00+09:00 to 2026-12-06T11:59:59.
    assert_eq!(forms[6].1[1].1, "1796439600");
    assert_eq!(forms[6].1[2].1, "1796525999");
}

#[tokio::test]
async fn measure_without_days_sends_no_dates() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .and(FormIs::new(&[
            ("action", "getmeas"),
            ("lastupdate", "1794000000"),
            ("meastypes", "1,6"),
            ("category", "2"),
        ]))
        .respond_with(ok(json!({"measuregrps": []})))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    sandbox
        .run(&[
            "measure",
            "--types",
            "weight,6",
            "--category",
            "goal",
            "--lastupdate",
            "1794000000",
        ])
        .assert_success();
}

// ---- Exit status ----

#[tokio::test]
async fn usage_errors_exit_2_before_any_request() {
    let server = MockServer::start().await;
    let sandbox = logged_in(&server).await;

    for (args, message) in [
        (
            &["sleep", "--since", "2026-11-05", "--until", "2026-11-04"][..],
            "--since 2026-11-05 is after --until 2026-11-04",
        ),
        (
            &["intraday", "--since", "2026-12-07"],
            "is after --until 2026-12-06",
        ),
        (
            &["measure", "--since", "2026-11-05", "--until", "2026-11-04"],
            "is after",
        ),
        (&["measure", "--types", "wieght"], "wieght"),
        (&["raw", "measure", "getmeas", "oops"], "is not `key=value`"),
        (&["raw", "../oauth2", "requesttoken"], "invalid argument"),
        (
            &["raw", "measure", "getmeas", "action=x"],
            "invalid argument",
        ),
        (
            &["login", "--scopes", "user.info,"],
            "separate scopes with commas",
        ),
    ] {
        let output = sandbox.run(args);
        output.assert_failure(2, message);
        assert_eq!(output.stdout, "", "{args:?}");
    }
    // clap's own usage errors.
    for args in [
        &["measure", "--since", "2026-1-1"][..],
        &["sleep", "--until", "2026-11-31"],
        &["measure", "--all", "--types", "weight"],
        &["-f", "csv", "measure"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.code(), Some(2), "{args:?}: {output:#?}");
    }
    let output = Sandbox::new(&server.uri())
        .with_app()
        .env("WITHINGS_NOW", "2026-12-06")
        .run(&["measure"]);
    output.assert_failure(2, "WITHINGS_NOW");
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(sandbox.token_file().exists());
}

#[tokio::test]
async fn an_api_error_exits_1_with_its_status() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .respond_with(failed(503, "Invalid params"))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    let output = sandbox.run(&["activity"]);

    output.assert_failure(
        1,
        "Withings answered with error status 503 (Invalid params)",
    );
    assert_eq!(output.stdout, "");
}

#[tokio::test]
async fn the_rate_limit_explains_the_polling_limit_and_lastupdate() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(failed(601, "Too Many Requests"))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    let output = sandbox.run(&["measure"]);

    output.assert_failure(1, "status 601: Too Many Requests");
    assert!(
        output
            .stderr
            .contains("about one polling request per user every 10 minutes"),
        "{output:#?}"
    );
    assert!(output.stderr.contains("--lastupdate"), "{output:#?}");
}

#[tokio::test]
async fn without_tokens_the_user_is_told_to_log_in() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri()).with_app();

    let output = sandbox.run(&["measure"]);

    output.assert_failure(1, "run `withings login`");
    assert_eq!(output.stdout, "");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn missing_credentials_say_where_to_put_them() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri());
    sandbox.store_valid_tokens();

    let output = sandbox.run(&["measure"]);

    output.assert_failure(1, "WITHINGS_CLIENT_ID is not set");
    assert!(output.stderr.contains("client.env"), "{output:#?}");
}

// ---- Tokens ----

/// Answers like `ok(body)` and records the token file as it was when the
/// request arrived.
struct SnapshotTokens {
    path: std::path::PathBuf,
    body: Value,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Respond for SnapshotTokens {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        self.seen.lock().unwrap().push(text);
        ok(self.body.clone())
    }
}

#[tokio::test]
async fn old_tokens_that_are_still_valid_are_used_as_they_are() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .and(bearer(STORED_ACCESS))
        .respond_with(ok(json!({"measuregrps": []})))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(&server.uri()).with_app();
    // 2100-01-01: the old shape kept `expires_at` in Unix seconds.
    sandbox.store_old_tokens(STORED_ACCESS, STORED_REFRESH, 4_102_444_800);
    let before = std::fs::read_to_string(sandbox.token_file()).unwrap();

    sandbox.run(&["measure"]).assert_success();

    assert_eq!(
        std::fs::read_to_string(sandbox.token_file()).unwrap(),
        before
    );
}

#[tokio::test]
async fn expired_old_tokens_are_refreshed_and_saved_before_they_are_used() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .and(FormIs::new(&[
            ("action", "requesttoken"),
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("grant_type", "refresh_token"),
            ("refresh_token", STORED_REFRESH),
        ]))
        .respond_with(token_response(NEW_ACCESS, NEW_REFRESH))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(&server.uri()).with_app();
    sandbox.store_old_tokens(STORED_ACCESS, STORED_REFRESH, 1_794_000_000);
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("POST"))
        .and(path("/measure"))
        .and(bearer(NEW_ACCESS))
        .respond_with(SnapshotTokens {
            path: sandbox.token_file(),
            body: json!({"measuregrps": []}),
            seen: Arc::clone(&seen),
        })
        .expect(1)
        .mount(&server)
        .await;

    sandbox.run(&["measure"]).assert_success();

    let seen = seen.lock().unwrap();
    assert!(
        seen[0].contains(NEW_REFRESH),
        "not saved before use: {seen:?}"
    );
    let stored = sandbox.stored_tokens();
    assert_eq!(stored["userid"], USERID);
    assert_eq!(stored["access_token"], NEW_ACCESS);
    assert_eq!(stored["refresh_token"], NEW_REFRESH);
    assert!(stored["expires_at"].is_string(), "{stored}");
    assert_eq!(file_mode(&sandbox.token_file()), 0o600);
}

/// As before the rebuild, a token is refreshed five minutes before it
/// expires (the library's default margin is one minute). The refresh uses
/// the real clock, not `WITHINGS_NOW`.
#[tokio::test]
async fn a_token_expiring_within_five_minutes_is_refreshed_first() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .and(form_has("refresh_token", STORED_REFRESH))
        .respond_with(token_response(NEW_ACCESS, NEW_REFRESH))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .and(bearer(NEW_ACCESS))
        .respond_with(ok(json!({"measuregrps": []})))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(&server.uri()).with_app();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let in_three_minutes = i64::try_from(now).unwrap() + 180;
    sandbox.store_old_tokens(STORED_ACCESS, STORED_REFRESH, in_three_minutes);

    sandbox.run(&["measure"]).assert_success();
}
#[tokio::test]
async fn a_rejected_refresh_token_asks_for_a_new_login() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .respond_with(failed(401, "invalid refresh_token"))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(&server.uri()).with_app();
    sandbox.store_old_tokens(STORED_ACCESS, STORED_REFRESH, 1_794_000_000);

    let output = sandbox.run(&["intraday", "--since", "2026-12-01", "--until", "2026-12-01"]);

    output.assert_failure(1, "run `withings login`");
    assert!(output.stderr.contains("login has expired"), "{output:#?}");
    assert_eq!(received_forms(&server).await.len(), 1, "no data request");
}

#[tokio::test]
async fn another_refusal_of_the_refresh_suggests_a_manual_login_if_it_persists() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .respond_with(failed(503, "Invalid params"))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(&server.uri()).with_app();
    sandbox.store_tokens(STORED_ACCESS, STORED_REFRESH, "2020-01-01T00:00:00Z");

    let output = sandbox.run(&["measure"]);

    output.assert_failure(1, "status 503: Invalid params");
    assert!(
        output
            .stderr
            .contains("if it persists, run `withings login --manual`"),
        "{output:#?}"
    );
    // The stored tokens are kept for the next try.
    assert_eq!(sandbox.stored_tokens()["refresh_token"], STORED_REFRESH);
}

#[tokio::test]
async fn a_token_withings_rejects_is_renewed_once_and_the_call_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(bearer(STORED_ACCESS))
        .respond_with(failed(401, "XRequestID: invalid_token"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .and(form_has("refresh_token", STORED_REFRESH))
        .respond_with(token_response(NEW_ACCESS, NEW_REFRESH))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(bearer(NEW_ACCESS))
        .respond_with(ok(
            json!({"activities": [{"date": "2026-12-06"}], "more": false}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    let output = sandbox.run(&["activity"]);

    output.assert_success();
    assert_eq!(output.stdout, "{\"date\":\"2026-12-06\"}\n");
    assert_eq!(sandbox.stored_tokens()["refresh_token"], NEW_REFRESH);
}

#[tokio::test]
async fn a_token_rejected_twice_points_to_login() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(failed(401, "invalid_token"))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .respond_with(token_response(NEW_ACCESS, NEW_REFRESH))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    let output = sandbox.run(&["measure"]);

    output.assert_failure(1, "with this CLI, run `withings login`");
}

// ---- Configuration ----

#[tokio::test]
async fn credentials_can_come_from_client_env_with_a_permission_warning() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(ok(json!({"measuregrps": []})))
        .expect(2)
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(&server.uri());
    sandbox.store_valid_tokens();
    let client_env = sandbox.config_dir().join("client.env");
    std::fs::write(
        &client_env,
        format!(
            "# test app\nWITHINGS_CLIENT_ID={CLIENT_ID}\nWITHINGS_CLIENT_SECRET=\"{CLIENT_SECRET}\"\n"
        ),
    )
    .unwrap();
    set_mode(&client_env, 0o644);

    let output = sandbox.run(&["measure"]);

    output.assert_success();
    assert!(
        output.stderr.starts_with("withings: warning:") && output.stderr.contains("chmod 600"),
        "{output:#?}"
    );
    set_mode(&client_env, 0o600);
    let output = sandbox.run(&["measure"]);
    assert_eq!(output.stderr, "");
}

#[tokio::test]
async fn a_malformed_client_env_names_the_line_but_not_its_content() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri());
    sandbox.store_valid_tokens();
    let client_env = sandbox.config_dir().join("client.env");
    std::fs::write(
        &client_env,
        format!("WITHINGS_CLIENT_ID={CLIENT_ID}\n{CLIENT_SECRET}\n"),
    )
    .unwrap();
    set_mode(&client_env, 0o600);

    let output = sandbox.run(&["measure"]);

    output.assert_failure(1, "client.env line 2 is not a `KEY=value` line");
    assert!(server.received_requests().await.unwrap().is_empty());
}

fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn file_mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

// ---- Output ----

#[tokio::test]
async fn a_closed_stdout_ends_the_output_quietly() {
    let server = MockServer::start().await;
    let groups: Vec<Value> = (0..5000)
        .map(|i| json!({"grpid": i, "date": 1_794_000_000 + i, "category": 1, "measures": [{"value": 6845, "type": 1, "unit": -2}]}))
        .collect();
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(ok(json!({"measuregrps": groups})))
        .mount(&server)
        .await;
    let activities: Vec<Value> = (0..5000)
        .map(|i| json!({"date": format!("d{i}")}))
        .collect();
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .respond_with(ok(json!({"activities": activities, "more": false})))
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    for args in [
        &["measure"][..],
        &["activity"],
        &["activity", "-f", "json"],
        &["measure", "-f", "table"],
    ] {
        let output = sandbox.spawn_with_closed_stdout(args).finish();
        output.assert_success();
        assert_eq!(output.stderr, "", "{args:?}");
    }
}

#[tokio::test]
async fn json_lines_of_earlier_pages_are_printed_before_a_later_page_fails() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(FormIs::new(&[
            ("action", "getactivity"),
            ("startdateymd", "2026-11-30"),
            ("enddateymd", "2026-12-06"),
        ]))
        .respond_with(ok(
            json!({"activities": [{"date": "2026-11-30"}], "more": true, "offset": 1}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(form_has("offset", "1"))
        .respond_with(failed(601, "Too Many Requests"))
        .expect(1)
        .mount(&server)
        .await;
    let sandbox = logged_in(&server).await;

    let output = sandbox.run(&["activity"]);

    output.assert_failure(1, "601");
    assert_eq!(output.stdout, "{\"date\":\"2026-11-30\"}\n");
}

// ---- login and logout ----

/// The `state` query parameter of the authorize URL printed on stderr.
fn state_of(url_line: &str) -> String {
    let query = url_line.trim().split_once('?').unwrap().1;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .unwrap()
        .to_owned()
}

async fn mount_code_exchange(server: &MockServer, code: &str, redirect_uri: &str, calls: u64) {
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .and(FormIs::new(&[
            ("action", "requesttoken"),
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
        ]))
        .respond_with(token_response(NEW_ACCESS, NEW_REFRESH))
        .expect(calls)
        .mount(server)
        .await;
}

const DEFAULT_REDIRECT: &str = "http://localhost:8765/callback";

#[tokio::test]
async fn manual_login_exchanges_the_pasted_redirect_and_saves_the_tokens() {
    let server = MockServer::start().await;
    mount_code_exchange(&server, "the-code", DEFAULT_REDIRECT, 1).await;
    let sandbox = Sandbox::new(&server.uri()).with_app();

    let mut running = sandbox.spawn(&["login", "--manual"]);
    let url = running.wait_for_stderr("/oauth2_user/authorize2?");
    assert!(
        url.contains("scope=user.info%2Cuser.metrics%2Cuser.activity"),
        "{url}"
    );
    assert!(url.contains(&format!("client_id={CLIENT_ID}")), "{url}");
    let state = state_of(&url);
    running.write_stdin(&format!("{DEFAULT_REDIRECT}?code=the-code&state={state}\n"));
    let output = running.finish();

    output.assert_success();
    output.assert_no_secrets(&["the-code"]);
    assert_eq!(output.stdout, "");
    assert!(output.stderr.contains("within 30 seconds"), "{output:#?}");
    assert!(
        output
            .stderr
            .contains(&format!("Logged in as Withings user {USERID}")),
        "{output:#?}"
    );
    let stored = sandbox.stored_tokens();
    assert_eq!(stored["access_token"], NEW_ACCESS);
    assert_eq!(stored["refresh_token"], NEW_REFRESH);
    assert_eq!(file_mode(&sandbox.token_file()), 0o600);
}

/// `auth` is kept as an alias, and a paste that lost the start of the
/// address (`<code>&state=...`) still works.
#[tokio::test]
async fn auth_manual_accepts_a_partial_paste() {
    let server = MockServer::start().await;
    mount_code_exchange(&server, "partial-code", DEFAULT_REDIRECT, 1).await;
    let sandbox = Sandbox::new(&server.uri()).with_app();

    let mut running = sandbox.spawn(&["auth", "--manual"]);
    let state = state_of(&running.wait_for_stderr("/oauth2_user/authorize2?"));
    running.write_stdin(&format!("partial-code&state={state}\n"));
    let output = running.finish();

    output.assert_success();
    output.assert_no_secrets(&["partial-code"]);
    assert_eq!(sandbox.stored_tokens()["access_token"], NEW_ACCESS);
}

#[tokio::test]
async fn manual_login_rejects_a_redirect_with_another_state() {
    let server = MockServer::start().await;
    mount_code_exchange(&server, "the-code", DEFAULT_REDIRECT, 0).await;
    let sandbox = Sandbox::new(&server.uri()).with_app();

    let mut running = sandbox.spawn(&["login", "--manual"]);
    running.wait_for_stderr("/oauth2_user/authorize2?");
    running.write_stdin("code=the-code&state=forged-state\n");
    let output = running.finish();

    output.assert_failure(1, "`state` does not match");
    output.assert_no_secrets(&["the-code"]);
    assert!(!sandbox.token_file().exists());
}

/// `state` protects error redirects too (RFC 6749 §10.12): a forged
/// `?error=access_denied` is a state mismatch, not the user declining.
#[tokio::test]
async fn manual_login_checks_the_state_of_an_error_redirect() {
    let server = MockServer::start().await;
    mount_code_exchange(&server, "the-code", DEFAULT_REDIRECT, 0).await;
    let sandbox = Sandbox::new(&server.uri()).with_app();

    let mut running = sandbox.spawn(&["login", "--manual"]);
    running.wait_for_stderr("/oauth2_user/authorize2?");
    running.write_stdin("error=access_denied&state=forged-state\n");
    let forged = running.finish();

    forged.assert_failure(1, "`state` does not match");
    forged.assert_no_secrets(&["the-code"]);
    assert!(!forged.stderr.contains("access_denied"), "{forged:#?}");

    let mut running = sandbox.spawn(&["login", "--manual"]);
    let state = state_of(&running.wait_for_stderr("/oauth2_user/authorize2?"));
    running.write_stdin(&format!("error=access_denied&state={state}\n"));
    let declined = running.finish();

    declined.assert_failure(1, "(access_denied)");
    declined.assert_no_secrets(&["the-code"]);
    assert!(!sandbox.token_file().exists());
}

/// A paste that lost `code=` and repeats the code (`<code>&<code>&state=..`)
/// is rejected without the error naming the repeated item, which is the code.
#[tokio::test]
async fn manual_login_rejects_a_repeated_bare_code_without_printing_it() {
    let server = MockServer::start().await;
    mount_code_exchange(&server, "repeated-code", DEFAULT_REDIRECT, 0).await;
    let sandbox = Sandbox::new(&server.uri()).with_app();

    let mut running = sandbox.spawn(&["login", "--manual"]);
    let state = state_of(&running.wait_for_stderr("/oauth2_user/authorize2?"));
    running.write_stdin(&format!("repeated-code&repeated-code&state={state}\n"));
    let output = running.finish();

    output.assert_failure(1, "repeats a parameter");
    output.assert_no_secrets(&["repeated-code"]);
    assert!(!sandbox.token_file().exists());
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Sends one GET like a browser would and returns the response.
fn browser_get(port: u16, target: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\nUser-Agent: test\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[tokio::test]
async fn login_receives_the_redirect_on_the_local_port() {
    let server = MockServer::start().await;
    let port = free_port();
    let redirect = format!("http://localhost:{port}/callback");
    mount_code_exchange(&server, "listener-code", &redirect, 1).await;
    let sandbox = Sandbox::new(&server.uri())
        .with_app()
        .env("WITHINGS_REDIRECT_URI", &redirect);

    let mut running = sandbox.spawn(&["login", "--scopes", "user.metrics"]);
    let url = running.wait_for_stderr("/oauth2_user/authorize2?");
    assert!(url.contains("scope=user.metrics&"), "{url}");
    let state = state_of(&url);
    running.wait_for_stderr("Waiting for the redirect");
    let favicon = browser_get(port, "/favicon.ico");
    assert!(favicon.starts_with("HTTP/1.1 404 "), "{favicon}");
    let page = browser_get(port, &format!("/callback?code=listener-code&state={state}"));
    let output = running.finish();

    assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
    assert!(page.contains("Logged in to Withings"), "{page}");
    assert!(!page.contains(NEW_ACCESS) && !page.contains("listener-code"));
    output.assert_success();
    output.assert_no_secrets(&["listener-code"]);
    assert_eq!(sandbox.stored_tokens()["access_token"], NEW_ACCESS);
}

#[tokio::test]
async fn login_on_the_local_port_rejects_another_state() {
    let server = MockServer::start().await;
    let port = free_port();
    let redirect = format!("http://127.0.0.1:{port}/cb");
    mount_code_exchange(&server, "listener-code", &redirect, 0).await;
    let sandbox = Sandbox::new(&server.uri())
        .with_app()
        .env("WITHINGS_REDIRECT_URI", &redirect);

    let mut running = sandbox.spawn(&["login"]);
    running.wait_for_stderr("Waiting for the redirect");
    let page = browser_get(port, "/cb?code=listener-code&state=forged");
    let output = running.finish();

    assert!(page.starts_with("HTTP/1.1 400 "), "{page}");
    assert!(!page.contains("listener-code"), "{page}");
    output.assert_failure(1, "`state` does not match");
    output.assert_no_secrets(&["listener-code"]);
    assert!(!sandbox.token_file().exists());
}

/// Withings rejects localhost callbacks at registration, so a public
/// redirect URI is the normal case: `login` then points to `--manual`.
#[tokio::test]
async fn login_with_a_public_redirect_uri_points_to_manual() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri())
        .with_app()
        .env("WITHINGS_REDIRECT_URI", "https://example.com/withings");

    let output = sandbox.run(&["login"]);

    output.assert_failure(1, "withings login --manual");
}

#[tokio::test]
async fn login_on_a_busy_port_fails_before_showing_the_url() {
    let server = MockServer::start().await;
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let sandbox = Sandbox::new(&server.uri()).with_app().env(
        "WITHINGS_REDIRECT_URI",
        &format!("http://localhost:{port}/callback"),
    );

    let output = sandbox.run(&["login"]);

    output.assert_failure(1, &format!("could not listen on 127.0.0.1:{port}"));
    assert!(
        !output.stderr.contains("/oauth2_user/authorize2"),
        "{output:#?}"
    );
    drop(busy);
}

#[tokio::test]
async fn login_gives_up_after_the_timeout() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri()).with_app().env(
        "WITHINGS_REDIRECT_URI",
        &format!("http://localhost:{}/cb", free_port()),
    );

    let output = sandbox.run(&["login", "--timeout", "1"]);

    output.assert_failure(1, "no login redirect arrived within 1 seconds");
}

#[tokio::test]
async fn logout_deletes_the_tokens_and_the_lock_without_credentials() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri());
    sandbox.store_valid_tokens();
    std::fs::write(sandbox.lock_file(), "").unwrap();

    let output = sandbox.run(&["logout"]);

    output.assert_success();
    assert!(output.stderr.contains("account settings"), "{output:#?}");
    assert!(!sandbox.token_file().exists());
    assert!(!sandbox.lock_file().exists());
    assert!(server.received_requests().await.unwrap().is_empty());
}
