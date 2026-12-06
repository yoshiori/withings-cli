//! `withings login` and `withings logout`.

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use withings::oauth::{
    App, AuthorizationRequest, FileTokenStore, Scope, TokenStore as _, parse_redirect,
};

use crate::callback::{bind_loopback, parse_loopback_redirect, respond, wait_for_callback};
use crate::config::{Config, Env, NO_BROWSER, TOKEN_FILE};
use crate::connect;
use crate::error::CliError;

const LOCK_SUFFIX: &str = ".lock";

/// What `login` asks for without `--scopes`: body measurements need
/// `user.metrics`; activity, sleep and workouts need `user.activity`.
pub const DEFAULT_SCOPES: [Scope; 3] = [Scope::UserInfo, Scope::UserMetrics, Scope::UserActivity];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginOptions {
    pub manual: bool,
    pub port: Option<u16>,
    pub scopes: Vec<String>,
    pub timeout: Duration,
}

/// The scopes to request: [`DEFAULT_SCOPES`] unless some are named.
///
/// A name this version does not know is requested as it is, with a warning
/// on `stderr`; Withings' consent page is what refuses a name that is not a
/// scope.
pub fn parse_scopes(names: &[String], stderr: &mut dyn Write) -> Result<Vec<Scope>, CliError> {
    if names.is_empty() {
        return Ok(DEFAULT_SCOPES.to_vec());
    }
    let mut scopes = Vec::with_capacity(names.len());
    for name in names {
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(CliError::usage(format!(
                "invalid scope {name:?}; separate scopes with commas, such as \
                 --scopes user.info,user.metrics"
            )));
        }
        let scope = Scope::from(name);
        if matches!(scope, Scope::Unknown(_)) {
            let known: Vec<&str> = Scope::ALL.iter().map(Scope::as_str).collect();
            let _ = writeln!(
                stderr,
                "withings: warning: requesting scope {name:?}, which this version does not \
                 know (known scopes: {}); Withings' consent page will refuse it if it is not a \
                 scope",
                known.join(", ")
            );
        }
        scopes.push(scope);
    }
    Ok(scopes)
}

pub async fn login(
    config: &Config,
    env: &Env,
    options: &LoginOptions,
    input: &mut dyn BufRead,
    stderr: &mut dyn Write,
) -> Result<(), CliError> {
    let scopes = parse_scopes(&options.scopes, stderr)?;
    let app = connect::app(config, env)?;
    let store = FileTokenStore::new(config.token_file());
    let userid = if options.manual {
        let request = app.authorize(&scopes)?;
        let _ = writeln!(
            stderr,
            "Open this URL in a browser and allow access:\n\n{}\n\n\
             Then, within 30 seconds, paste the address of the page the browser was sent to \
             (it may fail to load):",
            request.url()
        );
        let mut redirect = String::new();
        input.read_line(&mut redirect).map_err(|e| {
            CliError::other(format!(
                "could not read the redirect from standard input ({e})"
            ))
        })?;
        if redirect.trim().is_empty() {
            return Err(CliError::other(
                "no redirect was pasted; run `withings login --manual` again and paste the \
                 address the browser was sent to",
            ));
        }
        finish(&app, &request, &redirect, &store).await?
    } else {
        let redirect = parse_loopback_redirect(app.redirect_uri())?;
        let port = options.port.unwrap_or(redirect.port);
        // Listen before showing the URL, so a busy port fails before the user
        // approves anything.
        let listener = bind_loopback(port).await?;
        let request = app.authorize(&scopes)?;
        let _ = writeln!(
            stderr,
            "Open this URL in a browser and allow access:\n\n{}\n",
            request.url()
        );
        if env.get(NO_BROWSER).is_none() && !open_browser(request.url()) {
            let _ = writeln!(stderr, "(Could not open a browser; open the URL yourself.)");
        }
        let _ = writeln!(
            stderr,
            "Waiting for the redirect to {} on 127.0.0.1:{port} ...",
            redirect.path
        );
        let (mut stream, query) =
            wait_for_callback(&listener, &redirect.path, options.timeout).await?;
        let result = finish(&app, &request, &query, &store).await;
        let (status, page) = match result {
            Ok(_) => ("200 OK", "Logged in to Withings. You can close this tab.\n"),
            Err(_) => (
                "400 Bad Request",
                "The Withings login failed. See the terminal for details.\n",
            ),
        };
        respond(&mut stream, status, page).await;
        result?
    };
    let _ = writeln!(
        stderr,
        "Logged in as Withings user {userid}. Tokens saved to {}",
        store.path().display()
    );
    Ok(())
}

/// Checks the redirect against this login, exchanges the code right away
/// (Withings' codes expire after 30 seconds) and saves the tokens. Returns
/// the Withings user ID.
async fn finish(
    app: &App,
    request: &AuthorizationRequest,
    redirect: &str,
    store: &FileTokenStore,
) -> Result<String, CliError> {
    // A malformed redirect is bad input, not a bad argument: exit status 1,
    // like any other failed login.
    let code = parse_redirect(redirect, request.state()).map_err(|error| match error {
        withings::Error::InvalidArgument { .. } => CliError::other(error.to_string()),
        error => CliError::from(error),
    })?;
    let tokens = app.exchange_code(&code).await?;
    store.save(&tokens).await?;
    Ok(tokens.userid().to_owned())
}

/// Best effort: starts the platform's URL opener without waiting for it.
fn open_browser(url: &str) -> bool {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        // Not `cmd /c start`: cmd would split the URL at its `&`s.
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new("xdg-open")
    };
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// Deletes `tokens.json` and its `.lock` in `dir`. Withings' revoke call
/// needs a signed request (a nonce and a signature) that the library does
/// not make, so the login itself stays valid at Withings until it expires
/// or the user removes the application's access.
pub fn logout(dir: &Path, stderr: &mut dyn Write) -> Result<(), CliError> {
    let path = dir.join(TOKEN_FILE);
    let existed = path.exists();
    delete_token_files(&path)?;
    if existed {
        let _ = writeln!(
            stderr,
            "Deleted {}. The login is not revoked at Withings; to revoke this application's \
             access, remove it in your Withings account settings.",
            path.display()
        );
    } else {
        let _ = writeln!(stderr, "Not logged in; nothing to delete.");
    }
    Ok(())
}

fn delete_token_files(path: &Path) -> Result<(), CliError> {
    let mut lock = path.as_os_str().to_owned();
    lock.push(LOCK_SUFFIX);
    for file in [path, Path::new(&lock)] {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(CliError::other(format!(
                    "could not delete {} ({e}); delete it yourself to log out",
                    file.display()
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(names: &[&str]) -> (Result<Vec<Scope>, CliError>, String) {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let mut stderr = Vec::new();
        let result = parse_scopes(&names, &mut stderr);
        (result, String::from_utf8(stderr).unwrap())
    }

    #[test]
    fn scopes_default_to_what_the_cli_always_asked_and_can_be_named() {
        let (scopes, warnings) = parse(&[]);
        assert_eq!(
            scopes.unwrap(),
            [Scope::UserInfo, Scope::UserMetrics, Scope::UserActivity]
        );
        let (scopes, warnings_2) = parse(&["user.metrics", " user.sleepevents"]);
        assert_eq!(
            scopes.unwrap(),
            [Scope::UserMetrics, Scope::UserSleepEvents]
        );
        assert_eq!(warnings + &warnings_2, "");
    }

    #[test]
    fn unknown_scopes_are_requested_with_a_warning() {
        let (scopes, warnings) = parse(&["user.metrics", "user.future"]);
        let scopes = scopes.unwrap();
        assert_eq!(scopes[1].as_str(), "user.future");
        assert!(matches!(scopes[1], Scope::Unknown(_)));
        assert!(
            warnings.starts_with("withings: warning: requesting scope \"user.future\""),
            "{warnings}"
        );
        assert!(
            warnings.contains("known scopes: user.info, user.metrics"),
            "{warnings}"
        );
        assert_eq!(warnings.lines().count(), 1, "{warnings}");
    }

    #[test]
    fn empty_scope_names_are_refused() {
        for names in [&["user.info", ""][..], &[" "], &["user info"]] {
            let (result, _) = parse(names);
            let err = result.unwrap_err();
            assert_eq!(err.exit_code(), 2);
            assert!(
                err.to_string().contains("separate scopes with commas"),
                "{err}"
            );
        }
    }

    #[test]
    fn logout_removes_the_token_file_and_its_lock_and_ignores_missing_ones() {
        let dir = tempfile::tempdir().unwrap();
        let tokens = dir.path().join("tokens.json");
        let lock = dir.path().join("tokens.json.lock");
        std::fs::write(&tokens, "{}").unwrap();
        std::fs::write(&lock, "").unwrap();
        let mut stderr = Vec::new();
        logout(dir.path(), &mut stderr).unwrap();
        assert!(!tokens.exists() && !lock.exists());
        assert!(
            String::from_utf8(stderr)
                .unwrap()
                .contains("not revoked at Withings")
        );
        let mut stderr = Vec::new();
        logout(dir.path(), &mut stderr).unwrap();
        assert_eq!(
            String::from_utf8(stderr).unwrap(),
            "Not logged in; nothing to delete.\n"
        );
    }
}
