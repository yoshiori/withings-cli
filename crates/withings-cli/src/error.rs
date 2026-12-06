//! The CLI's errors, their messages and exit codes.

use std::fmt;

/// Exit code of a failed command.
pub const EXIT_FAILURE: u8 = 1;
/// Exit code of a usage error, the same as clap's.
pub const EXIT_USAGE: u8 = 2;

/// Why a command failed. `Display` is the message printed after `withings: `.
#[derive(Debug)]
pub enum CliError {
    /// The arguments are wrong (exit code 2).
    Usage(String),
    /// The library failed (exit code 1, or 2 for an invalid argument).
    Withings(withings::Error),
    /// Anything else (exit code 1).
    Other(String),
}

impl CliError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            // The library only reports an invalid argument for what the user
            // typed (the service or action of `raw`), before any request;
            // `login` turns a malformed pasted redirect into `Other`.
            Self::Usage(_) | Self::Withings(withings::Error::InvalidArgument { .. }) => EXIT_USAGE,
            Self::Withings(_) | Self::Other(_) => EXIT_FAILURE,
        }
    }
}

impl From<withings::Error> for CliError {
    fn from(error: withings::Error) -> Self {
        Self::Withings(error)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) | Self::Other(message) => f.write_str(message),
            // The library's own remedies talk about running the OAuth flow in
            // code; for the CLI that is one command.
            Self::Withings(withings::Error::ReauthRequired { message, .. }) => write!(
                f,
                "not logged in, or the Withings login has expired ({message}); run \
                 `withings login`"
            ),
            Self::Withings(error @ withings::Error::Unauthorized { .. }) => {
                write!(f, "{error}; with this CLI, run `withings login`")
            }
            Self::Withings(withings::Error::RateLimited { message, .. }) => write!(
                f,
                "Withings rate limit reached (status 601: {}); Withings allows about one \
                 polling request per user every 10 minutes: wait before running it again, and \
                 pass --lastupdate to fetch only what changed",
                if message.is_empty() {
                    "no message"
                } else {
                    message
                }
            ),
            Self::Withings(error @ withings::Error::OAuth { .. }) => write!(
                f,
                "{error}; with this CLI, if it persists, run `withings login --manual`"
            ),
            Self::Withings(error) => write!(f, "{error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use withings::ClientSecret;
    use withings::oauth::{App, MemoryTokenStore, RefreshingTokenSource};

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// `withings::Error` variants cannot be built outside the library, so get
    /// one the way the CLI does: from a call with nothing logged in.
    fn reauth_required() -> withings::Error {
        use withings::TokenSource as _;
        let source = RefreshingTokenSource::new(
            App::new("id", ClientSecret::new("secret"), "http://localhost/cb"),
            MemoryTokenStore::new(),
        );
        block_on(source.access_token()).unwrap_err()
    }

    fn invalid_argument() -> withings::Error {
        let client = withings::Client::builder()
            .access_token("t")
            .build()
            .unwrap();
        block_on(client.raw().call("../oauth2", "x", &[])).unwrap_err()
    }

    #[test]
    fn usage_errors_exit_2_and_everything_else_1() {
        assert_eq!(CliError::usage("x").exit_code(), 2);
        assert_eq!(CliError::other("x").exit_code(), 1);
        assert_eq!(CliError::from(reauth_required()).exit_code(), 1);
        assert_eq!(CliError::from(invalid_argument()).exit_code(), 2);
    }

    #[test]
    fn reauth_required_tells_to_run_login() {
        let message = CliError::from(reauth_required()).to_string();
        assert!(message.starts_with("not logged in, or the Withings login has expired ("));
        assert!(message.ends_with("; run `withings login`"), "{message}");
    }

    #[test]
    fn other_library_errors_keep_their_message() {
        let error =
            withings::oauth::parse_redirect("error=access_denied&state=s", "s").unwrap_err();
        let expected = error.to_string();
        assert_eq!(CliError::from(error).to_string(), expected);
    }
}
