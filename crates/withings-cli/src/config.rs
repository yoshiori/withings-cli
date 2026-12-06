//! Where the CLI keeps its files and how it finds the application's
//! credentials.
//!
//! Everything here except [`load`] is pure: it works on an [`Env`] snapshot
//! and file contents passed in, so tests never touch the real home directory.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::CliError;

pub const CLIENT_ID: &str = "WITHINGS_CLIENT_ID";
pub const CLIENT_SECRET: &str = "WITHINGS_CLIENT_SECRET";
pub const REDIRECT_URI: &str = "WITHINGS_REDIRECT_URI";

/// Used when neither the environment nor `client.env` names a redirect URI.
pub const DEFAULT_REDIRECT_URI: &str = "http://localhost:8765/callback";
pub const APP_DIR: &str = "withings";
pub const CLIENT_ENV_FILE: &str = "client.env";
pub const TOKEN_FILE: &str = "tokens.json";

/// Testing overrides, read from the environment only (never from
/// `client.env`): they point the CLI at a mock server.
pub const API_BASE_URL: &str = "WITHINGS_API_BASE_URL";
pub const AUTHORIZE_URL: &str = "WITHINGS_AUTHORIZE_URL";
pub const TOKEN_URL: &str = "WITHINGS_TOKEN_URL";
/// Set to a non-empty value to keep `login` from starting a browser.
pub const NO_BROWSER: &str = "WITHINGS_NO_BROWSER";
/// An RFC 3339 instant used as "now", so that tests can pin the ranges
/// the commands request when `--since` or `--until` is left out.
pub const NOW: &str = "WITHINGS_NOW";

/// The `WITHINGS_NOW` override, if set.
pub fn now_override(env: &Env) -> Result<Option<jiff::Timestamp>, CliError> {
    env.get(NOW)
        .map(|value| {
            value.parse().map_err(|e| {
                CliError::usage(format!(
                    "{NOW}={value:?} is not an instant such as 2026-12-05T00:00:00Z ({e}); \
                     unset it to use the clock"
                ))
            })
        })
        .transpose()
}

/// A snapshot of the environment variables that are valid UTF-8.
#[derive(Debug, Clone, Default)]
pub struct Env(HashMap<String, String>);

impl Env {
    pub fn from_process() -> Self {
        Self(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
        )
    }

    /// The variable's value, treating an empty value as unset.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

impl<const N: usize> From<[(&str, &str); N]> for Env {
    fn from(pairs: [(&str, &str); N]) -> Self {
        Self(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        )
    }
}

/// The directory holding `client.env` and `tokens.json`:
/// `$XDG_CONFIG_HOME/withings`, else `$HOME/.config/withings`, else (on
/// Windows) `%APPDATA%\withings`. A relative `XDG_CONFIG_HOME` is ignored, as
/// the XDG spec requires.
pub fn config_dir(env: &Env) -> Result<PathBuf, CliError> {
    if let Some(xdg) = env.get("XDG_CONFIG_HOME").map(Path::new)
        && xdg.is_absolute()
    {
        return Ok(xdg.join(APP_DIR));
    }
    if let Some(home) = env.get("HOME") {
        return Ok(Path::new(home).join(".config").join(APP_DIR));
    }
    if let Some(appdata) = env.get("APPDATA") {
        return Ok(Path::new(appdata).join(APP_DIR));
    }
    Err(CliError::other(
        "cannot find a configuration directory: neither XDG_CONFIG_HOME nor HOME is set; \
         set one of them",
    ))
}

/// Parses `client.env`: `KEY=value` lines, blank lines and `#` comment lines.
/// Whitespace around keys and values is trimmed, and a value wrapped in
/// matching single or double quotes is unquoted.
///
/// Errors name the line number only, never its content: the file holds the
/// client secret.
pub fn parse_env_file(contents: &str, path: &Path) -> Result<HashMap<String, String>, CliError> {
    let mut values = HashMap::new();
    for (index, line) in contents.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let malformed = || {
            CliError::other(format!(
                "{} line {} is not a `KEY=value` line; fix or remove it",
                path.display(),
                index + 1
            ))
        };
        let (key, value) = line.split_once('=').ok_or_else(malformed)?;
        let key = key.trim();
        if key.is_empty() {
            return Err(malformed());
        }
        values.insert(key.to_owned(), unquote(value.trim()).to_owned());
    }
    Ok(values)
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|v| v.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// The application's credentials, each from the environment or else
/// `client.env`.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub redirect_uri: String,
    /// Where `client.env` is (or would be), for error messages.
    pub file: PathBuf,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("redirect_uri", &self.redirect_uri)
            .field("file", &self.file)
            .finish()
    }
}

impl Credentials {
    pub fn client_id(&self) -> Result<&str, CliError> {
        self.require(CLIENT_ID, self.client_id.as_deref())
    }

    pub fn client_secret(&self) -> Result<&str, CliError> {
        self.require(CLIENT_SECRET, self.client_secret.as_deref())
    }

    fn require<'a>(&self, key: &str, value: Option<&'a str>) -> Result<&'a str, CliError> {
        value.ok_or_else(|| {
            CliError::other(format!(
                "{key} is not set; set it in the environment or in {} (copy it from your \
                 application in the Withings developer dashboard)",
                self.file.display()
            ))
        })
    }
}

/// Combines the environment with the parsed `client.env`; the environment
/// wins.
pub fn resolve_credentials(
    env: &Env,
    file_values: &HashMap<String, String>,
    file: PathBuf,
) -> Credentials {
    let lookup = |key: &str| {
        env.get(key)
            .or_else(|| {
                file_values
                    .get(key)
                    .map(String::as_str)
                    .filter(|v| !v.is_empty())
            })
            .map(str::to_owned)
    };
    Credentials {
        client_id: lookup(CLIENT_ID),
        client_secret: lookup(CLIENT_SECRET),
        redirect_uri: lookup(REDIRECT_URI).unwrap_or_else(|| DEFAULT_REDIRECT_URI.to_owned()),
        file,
    }
}

/// The warning to print when `client.env` (holding the client secret) can be
/// read by other users, given its Unix permission bits.
pub fn permission_warning(mode: u32, path: &Path) -> Option<String> {
    (mode & 0o077 != 0).then(|| {
        format!(
            "warning: {} can be read or written by other users and holds the client secret; \
             run `chmod 600 {}`",
            path.display(),
            path.display()
        )
    })
}

/// Everything the commands need from the configuration directory.
#[derive(Debug)]
pub struct Config {
    pub dir: PathBuf,
    pub credentials: Credentials,
    /// Warnings to print to stderr.
    pub warnings: Vec<String>,
}

impl Config {
    pub fn token_file(&self) -> PathBuf {
        self.dir.join(TOKEN_FILE)
    }
}

/// Reads `client.env` (a missing file is fine) and resolves the credentials.
pub fn load(env: &Env) -> Result<Config, CliError> {
    let dir = config_dir(env)?;
    let file = dir.join(CLIENT_ENV_FILE);
    let mut warnings = Vec::new();
    let values = match std::fs::read_to_string(&file) {
        Ok(contents) => {
            if let Some(warning) = file_mode(&file).and_then(|mode| permission_warning(mode, &file))
            {
                warnings.push(warning);
            }
            parse_env_file(&contents, &file)?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => HashMap::new(),
        Err(e) => {
            return Err(CliError::other(format!(
                "could not read {} ({e}); check that it is readable by this user",
                file.display()
            )));
        }
    };
    let credentials = resolve_credentials(env, &values, file);
    Ok(Config {
        dir,
        credentials,
        warnings,
    })
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).ok().map(|m| m.permissions().mode())
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(contents: &str) -> Result<HashMap<String, String>, CliError> {
        parse_env_file(contents, Path::new("/cfg/client.env"))
    }

    #[test]
    fn now_can_be_pinned_for_tests() {
        assert_eq!(now_override(&Env::default()).unwrap(), None);
        assert_eq!(
            now_override(&Env::from([(NOW, "2026-12-05T01:02:03Z")])).unwrap(),
            Some("2026-12-05T01:02:03Z".parse().unwrap())
        );
        let error = now_override(&Env::from([(NOW, "2026-12-05")])).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("WITHINGS_NOW"), "{error}");
    }

    #[test]
    fn env_file_parses_keys_comments_blank_lines_and_quotes() {
        let values = parse(
            "# Withings app\n\
             \n\
             WITHINGS_CLIENT_ID=abc\n  WITHINGS_CLIENT_SECRET = \"s e c\"  \n\
             WITHINGS_REDIRECT_URI='http://localhost:1/cb'\n\
             EMPTY=\n\
             WITH_EQUALS=a=b\n\
             HALF_QUOTED=\"x\n",
        )
        .unwrap();
        assert_eq!(values["WITHINGS_CLIENT_ID"], "abc");
        assert_eq!(values["WITHINGS_CLIENT_SECRET"], "s e c");
        assert_eq!(values["WITHINGS_REDIRECT_URI"], "http://localhost:1/cb");
        assert_eq!(values["EMPTY"], "");
        assert_eq!(values["WITH_EQUALS"], "a=b");
        assert_eq!(values["HALF_QUOTED"], "\"x");
        assert_eq!(values.len(), 6);
    }

    #[test]
    fn env_file_errors_name_the_line_but_not_its_content() {
        let err = parse("A=1\nsupersecretvalue\n").unwrap_err().to_string();
        assert!(err.contains("/cfg/client.env line 2"), "{err}");
        assert!(!err.contains("supersecretvalue"), "{err}");
        assert!(parse("=value").is_err());
    }

    #[test]
    fn config_dir_prefers_absolute_xdg_then_home_then_appdata() {
        let dir = |pairs: &[(&str, &str)]| {
            let env = Env(pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect());
            config_dir(&env).map_err(|e| e.to_string())
        };
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/home/u")]),
            Ok(PathBuf::from("/xdg/withings"))
        );
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", "relative"), ("HOME", "/home/u")]),
            Ok(PathBuf::from("/home/u/.config/withings"))
        );
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", ""), ("HOME", "/home/u")]),
            Ok(PathBuf::from("/home/u/.config/withings"))
        );
        assert_eq!(
            dir(&[("APPDATA", "/appdata")]),
            Ok(PathBuf::from("/appdata/withings"))
        );
        assert!(dir(&[]).unwrap_err().contains("HOME"));
    }

    fn file_values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn credentials_come_from_env_first_then_file_then_defaults() {
        let file = PathBuf::from("/cfg/client.env");
        // Environment only.
        let c = resolve_credentials(
            &Env::from([(CLIENT_ID, "env-id"), (CLIENT_SECRET, "env-secret")]),
            &HashMap::new(),
            file.clone(),
        );
        assert_eq!(c.client_id.as_deref(), Some("env-id"));
        assert_eq!(c.client_secret.as_deref(), Some("env-secret"));
        assert_eq!(c.redirect_uri, DEFAULT_REDIRECT_URI);
        // File only.
        let c = resolve_credentials(
            &Env::default(),
            &file_values(&[
                (CLIENT_ID, "file-id"),
                (CLIENT_SECRET, "file-secret"),
                (REDIRECT_URI, "http://localhost:9/cb"),
            ]),
            file.clone(),
        );
        assert_eq!(c.client_id.as_deref(), Some("file-id"));
        assert_eq!(c.client_secret.as_deref(), Some("file-secret"));
        assert_eq!(c.redirect_uri, "http://localhost:9/cb");
        // Both: the environment wins per key; empty values count as unset.
        let c = resolve_credentials(
            &Env::from([
                (CLIENT_ID, "env-id"),
                (CLIENT_SECRET, ""),
                (REDIRECT_URI, ""),
            ]),
            &file_values(&[
                (CLIENT_ID, "file-id"),
                (CLIENT_SECRET, "file-secret"),
                (REDIRECT_URI, ""),
            ]),
            file.clone(),
        );
        assert_eq!(c.client_id.as_deref(), Some("env-id"));
        assert_eq!(c.client_secret.as_deref(), Some("file-secret"));
        assert_eq!(c.redirect_uri, DEFAULT_REDIRECT_URI);
        // Neither.
        let c = resolve_credentials(&Env::default(), &HashMap::new(), file);
        let err = c.client_id().unwrap_err().to_string();
        assert!(err.contains("WITHINGS_CLIENT_ID is not set"), "{err}");
        assert!(err.contains("/cfg/client.env"), "{err}");
        assert!(
            c.client_secret()
                .unwrap_err()
                .to_string()
                .contains("WITHINGS_CLIENT_SECRET")
        );
    }

    #[test]
    fn credentials_debug_redacts_the_secret() {
        let c = resolve_credentials(
            &Env::from([(CLIENT_SECRET, "the-secret")]),
            &HashMap::new(),
            PathBuf::from("/x"),
        );
        assert!(!format!("{c:?}").contains("the-secret"));
    }

    #[test]
    fn permission_warning_fires_for_group_or_world_bits_only() {
        let path = Path::new("/cfg/client.env");
        assert_eq!(permission_warning(0o100600, path), None);
        assert_eq!(permission_warning(0o100400, path), None);
        for mode in [0o100640, 0o100604, 0o100660, 0o100644, 0o100610] {
            let warning = permission_warning(mode, path).expect("should warn");
            assert!(warning.contains("chmod 600 /cfg/client.env"), "{warning}");
        }
    }
}
