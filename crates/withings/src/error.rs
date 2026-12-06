use std::fmt;

use crate::DecodeReason;

/// A `Result` whose error is [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Everything that can go wrong when talking to the Withings API.
///
/// Every message states the cause and what to do about it. No error ever
/// contains an access token, a client secret or a successful response body
/// (which holds health data).
///
/// The `Display` texts are for people and are not part of the stable API:
/// they may change in any release. Branch on the variants and their fields
/// instead ([`ReauthReason`], [`status`](Self::status)).
///
/// # Withings status codes
///
/// Withings answers almost everything with HTTP 200 and a JSON envelope
/// `{"status": N, "body": {...}, "error": "..."}`; a non-zero `status` is an
/// error. Status 401 becomes [`Unauthorized`](Self::Unauthorized), 601
/// [`RateLimited`](Self::RateLimited), and any other non-zero status
/// [`Api`](Self::Api) (or [`OAuth`](Self::OAuth) from the token endpoint).
/// [`status`](Self::status) returns the code for all of them.
///
/// # Errors of a request
///
/// Every method that sends a request to the Withings API can return
/// [`TokenSource`](Self::TokenSource) (no access token could be obtained,
/// [`Client`](crate::Client) only), one of the status errors
/// ([`Unauthorized`](Self::Unauthorized), [`RateLimited`](Self::RateLimited),
/// [`Api`](Self::Api)), [`HttpStatus`](Self::HttpStatus) (a non-success HTTP
/// status, such as a proxy's error page), [`Transport`](Self::Transport) (the
/// request could not be sent or the response not read) and
/// [`Decode`](Self::Decode) (a response does not match the expected type).
/// The `# Errors` section of each method names the errors it adds.
///
/// # Error chain
///
/// [`Transport`](Self::Transport), [`TokenSource`](Self::TokenSource) and
/// [`TokenStore`](Self::TokenStore) wrap another error. Their `Display`
/// names that error's own message, so the text is useful by itself, and
/// [`source`](std::error::Error::source) continues with *that error's*
/// source. Walking the chain (as `anyhow`'s `{:#}` does) therefore prints
/// every message exactly once. The wrapped error itself is in the variant's
/// `source` field; the concrete type behind `Transport`'s `source` is
/// unspecified. [`Decode`](Self::Decode) has no source: serde's message
/// quotes the response value that failed, so it is replaced by the path and
/// a [`DecodeReason`], and neither `Display`, `Debug` nor the chain can show
/// a value from the response.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Envelope status 401: Withings rejected the access token, and the
    /// [`TokenSource`](crate::TokenSource) did not supply a different one (or
    /// the retry with it was rejected too).
    #[non_exhaustive]
    Unauthorized {
        /// The envelope's `error` message (at most 1 KiB).
        message: String,
    },

    /// Envelope status 601: too many requests. Withings allows about one
    /// polling request per user every 10 minutes, so this is never retried
    /// automatically.
    #[non_exhaustive]
    RateLimited {
        /// The envelope's `error` message (at most 1 KiB).
        message: String,
    },

    /// Any other non-zero envelope status from a data service.
    #[non_exhaustive]
    Api {
        /// The envelope's `status`. The API reference's "Response Status"
        /// section lists the families (invalid params, authentication
        /// failed, timeout, ...).
        status: i64,
        /// The envelope's `error` message (at most 1 KiB).
        message: String,
    },

    /// A non-success HTTP status. Withings itself answers HTTP 200 with a
    /// status in the envelope, so this usually comes from a proxy or an
    /// outage.
    #[non_exhaustive]
    HttpStatus {
        /// The HTTP status code.
        status: u16,
        /// The start of the response body (at most 1 KiB). Only non-success
        /// responses get here, and their bodies are error pages, not the
        /// user's data.
        body: String,
    },

    /// The request could not be sent or the response could not be read.
    #[non_exhaustive]
    Transport {
        /// The underlying I/O or HTTP error. Its concrete type is unspecified.
        source: BoxError,
    },

    /// A successful response did not match the expected type.
    ///
    /// Neither field contains anything from the response: `path` is built
    /// from the model's field names and array indexes, and `reason` from a
    /// closed set. serde's own message, which quotes the value that failed,
    /// is not kept.
    #[non_exhaustive]
    Decode {
        /// Where in the JSON document decoding failed, such as
        /// `body.series[3].date`. For a missing field it ends with the
        /// field's name; for invalid JSON it may be `.`.
        path: String,
        /// Why decoding failed there.
        reason: DecodeReason,
    },

    /// A successful response broke the API's protocol, such as a list that
    /// kept announcing more pages.
    #[non_exhaustive]
    InvalidResponse {
        /// What was wrong and what to do about it.
        message: String,
    },

    /// The client configuration is invalid.
    #[non_exhaustive]
    InvalidConfig {
        /// What is wrong and how to fix it.
        message: String,
    },

    /// An argument passed to a request method is invalid.
    #[non_exhaustive]
    InvalidArgument {
        /// What is wrong and how to fix it.
        message: String,
    },

    /// The [`TokenSource`](crate::TokenSource) failed to produce a token.
    #[non_exhaustive]
    TokenSource {
        /// The error raised by the token source.
        source: BoxError,
    },

    /// Withings' token endpoint (`v2/oauth2`, action `requesttoken`) refused
    /// to exchange a code or refresh a token: its envelope carried a non-zero
    /// status other than 601.
    #[non_exhaustive]
    OAuth {
        /// The envelope's `status`.
        status: i64,
        /// The envelope's `error` message (at most 1 KiB).
        message: String,
    },

    /// The authorization redirect carried an `error` parameter instead of a
    /// code (for example `access_denied` when the user declined).
    #[non_exhaustive]
    AuthorizationFailed {
        /// The redirect's `error` parameter.
        error: String,
        /// The redirect's `error_description` parameter, if any.
        description: Option<String>,
    },

    /// The stored login cannot be used any more: nothing is stored, there is
    /// no refresh token, or Withings rejected the refresh token.
    #[non_exhaustive]
    ReauthRequired {
        /// Why the stored tokens cannot be used.
        reason: ReauthReason,
        /// The same, for people, with details such as Withings' status.
        message: String,
    },

    /// The `state` of an authorization redirect differs from the one the
    /// login was started with (see [`oauth::parse_redirect`](crate::oauth::parse_redirect)).
    #[non_exhaustive]
    StateMismatch {},

    /// A [`TokenStore`](crate::oauth::TokenStore) could not load or save tokens.
    #[non_exhaustive]
    TokenStore {
        /// The error raised by the store; it names the file and what to do.
        source: BoxError,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized { message } => write!(
                f,
                "Withings rejected the access token (status 401: {}): it is expired, revoked \
                 or invalid; obtain a new one (refresh it, or run the OAuth login flow again)",
                or_no_message(message)
            ),
            Self::RateLimited { message } => write!(
                f,
                "Withings rate limit exceeded (status 601: {}); Withings allows about one \
                 polling request per user every 10 minutes: wait before retrying, and ask only \
                 for data changed since the last fetch",
                or_no_message(message)
            ),
            Self::Api { status, message } => write!(
                f,
                "Withings answered with error status {status} ({}); check the service, action \
                 and parameters, and report it if it persists",
                or_no_message(message)
            ),
            Self::HttpStatus { status, body } => write!(
                f,
                "Withings answered with unexpected HTTP status {status}; retry later, and \
                 report it if it persists (response starts with: {body:?})"
            ),
            // `{source}` is the wrapped error's own message only; its causes
            // follow through `Error::source`.
            Self::Transport { source } => write!(
                f,
                "could not reach the Withings API ({source}); check the network connection \
                 and the base URL, then retry"
            ),
            Self::Decode { path, reason } => write!(
                f,
                "could not decode the Withings response at `{path}`: {reason}; the API may \
                 have changed: please report it, and use `Client::raw` meanwhile"
            ),
            Self::InvalidResponse { message } => {
                write!(f, "invalid response from Withings: {message}")
            }
            Self::InvalidConfig { message } => {
                write!(f, "invalid client configuration: {message}")
            }
            Self::InvalidArgument { message } => write!(f, "invalid argument: {message}"),
            Self::TokenSource { source } => write!(
                f,
                "the token source failed to provide an access token: {source}"
            ),
            Self::OAuth { status, message } => write!(
                f,
                "Withings' OAuth server refused the request (status {status}: {}); check the \
                 application's client ID, client secret and redirect URI, or run the login \
                 flow again",
                or_no_message(message)
            ),
            Self::AuthorizationFailed { error, description } => write!(
                f,
                "the authorization was not granted ({error}{}); allow access on the Withings \
                 consent page, then start the login flow again",
                description
                    .as_deref()
                    .map_or_else(String::new, |d| format!(": {d}"))
            ),
            Self::ReauthRequired { message, .. } => write!(
                f,
                "the Withings login has to be renewed ({message}); run the OAuth login flow \
                 again (authorize, then exchange the code) and store the new tokens"
            ),
            Self::StateMismatch {} => f.write_str(
                "the OAuth redirect's `state` does not match this login attempt: the redirect \
                 may be forged or belong to an older attempt; start the login flow again and \
                 use the redirect that follows it",
            ),
            Self::TokenStore { source } => write!(f, "the token store failed: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            // Display already names the wrapped error; continue below it.
            Self::Transport { source }
            | Self::TokenSource { source }
            | Self::TokenStore { source } => source.source(),
            _ => None,
        }
    }
}

impl Error {
    /// Wraps a failure inside a user-supplied [`TokenSource`](crate::TokenSource).
    ///
    /// Use this from `TokenSource` implementations to report errors of your own.
    pub fn token_source(source: impl Into<BoxError>) -> Self {
        Self::TokenSource {
            source: source.into(),
        }
    }

    /// Wraps a failure inside a [`TokenStore`](crate::oauth::TokenStore).
    ///
    /// Use this from `TokenStore` implementations; say in `source` what failed
    /// and how to fix it, and never include a token.
    pub fn token_store(source: impl Into<BoxError>) -> Self {
        Self::TokenStore {
            source: source.into(),
        }
    }

    /// The Withings envelope status, for errors that carry one
    /// ([`Unauthorized`](Self::Unauthorized) 401,
    /// [`RateLimited`](Self::RateLimited) 601, [`Api`](Self::Api) and
    /// [`OAuth`](Self::OAuth)).
    pub fn status(&self) -> Option<i64> {
        match self {
            Self::Unauthorized { .. } => Some(crate::http::STATUS_INVALID_TOKEN),
            Self::RateLimited { .. } => Some(crate::http::STATUS_RATE_LIMITED),
            Self::Api { status, .. } | Self::OAuth { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// Whether this is a [`Error::Transport`] error caused by a timeout.
    pub fn is_timeout(&self) -> bool {
        match self {
            Self::Transport { source } => source
                .downcast_ref::<reqwest::Error>()
                .is_some_and(reqwest::Error::is_timeout),
            _ => false,
        }
    }

    pub(crate) fn reauth_required(reason: ReauthReason, message: impl Into<String>) -> Self {
        Self::ReauthRequired {
            reason,
            message: message.into(),
        }
    }

    pub(crate) fn transport(source: reqwest::Error) -> Self {
        // Drop the URL: an error message does not need it.
        Self::Transport {
            source: Box::new(source.without_url()),
        }
    }

    pub(crate) fn invalid_config(message: impl Into<String>) -> Self {
        Self::InvalidConfig {
            message: message.into(),
        }
    }

    pub(crate) fn invalid_argument(message: impl Into<String>) -> Self {
        Self::InvalidArgument {
            message: message.into(),
        }
    }

    pub(crate) fn invalid_response(message: impl Into<String>) -> Self {
        Self::InvalidResponse {
            message: message.into(),
        }
    }
}

fn or_no_message(message: &str) -> &str {
    if message.trim().is_empty() {
        "no message given"
    } else {
        message
    }
}

/// Why [`Error::ReauthRequired`] was returned: what a program can tell the
/// user, or decide, without reading the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReauthReason {
    /// The [`TokenStore`](crate::oauth::TokenStore) holds no tokens: the
    /// user never logged in, or logged out.
    NoTokensStored,
    /// The access token has expired (or was rejected) and no refresh token
    /// is stored to renew it.
    NoRefreshToken,
    /// Withings rejected the stored refresh token: it was revoked, has
    /// expired, or was already rotated away.
    ///
    /// The spec does not name the status of a rejected refresh token, so the
    /// statuses its "Response Status" section files under "Authentication
    /// failed" (100 to 102, 200 and 401) count as a rejection; any other
    /// status is returned as [`Error::OAuth`] instead.
    RefreshTokenRejected,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> String {
        "some message".to_owned()
    }

    #[test]
    fn messages_state_cause_and_remedy() {
        let cases: Vec<(Error, &[&str])> = vec![
            (
                Error::Unauthorized { message: message() },
                &[
                    "401",
                    "some message",
                    "expired, revoked or invalid",
                    "login flow",
                ],
            ),
            (
                Error::RateLimited { message: message() },
                &["601", "some message", "10 minutes", "wait"],
            ),
            (
                Error::Api {
                    status: 503,
                    message: message(),
                },
                &["503", "some message", "parameters"],
            ),
            (
                Error::Api {
                    status: 2554,
                    message: String::new(),
                },
                &["2554", "no message given"],
            ),
            (
                Error::HttpStatus {
                    status: 502,
                    body: "unavailable".into(),
                },
                &["502", "retry later", "unavailable"],
            ),
            (
                Error::invalid_config("no token; call access_token()"),
                &["configuration", "access_token()"],
            ),
            (
                Error::token_source("disk on fire"),
                &["token source", "disk on fire"],
            ),
            (
                Error::OAuth {
                    status: 503,
                    message: "Invalid Params: invalid code".into(),
                },
                &[
                    "status 503: Invalid Params: invalid code",
                    "client ID",
                    "login flow",
                ],
            ),
            (
                Error::AuthorizationFailed {
                    error: "access_denied".into(),
                    description: Some("User denied".into()),
                },
                &["(access_denied: User denied)", "login flow again"],
            ),
            (
                Error::AuthorizationFailed {
                    error: "access_denied".into(),
                    description: None,
                },
                &["(access_denied)", "consent page"],
            ),
            (
                Error::reauth_required(ReauthReason::NoTokensStored, "no tokens are stored"),
                &["no tokens are stored", "login flow again"],
            ),
            (
                Error::StateMismatch {},
                &["state", "forged", "start the login flow again"],
            ),
            (
                Error::token_store("token file /x is corrupt; delete it"),
                &["token store", "/x", "delete it"],
            ),
            (
                Error::invalid_response("paging did not end"),
                &["invalid response", "paging did not end"],
            ),
        ];
        for (error, needles) in cases {
            let message = error.to_string();
            for needle in needles {
                assert!(message.contains(needle), "{message:?} lacks {needle:?}");
            }
        }
    }

    #[test]
    fn status_is_the_envelope_status() {
        assert_eq!(
            Error::Unauthorized { message: message() }.status(),
            Some(401)
        );
        assert_eq!(
            Error::RateLimited { message: message() }.status(),
            Some(601)
        );
        assert_eq!(
            Error::Api {
                status: 503,
                message: message()
            }
            .status(),
            Some(503)
        );
        assert_eq!(
            Error::OAuth {
                status: 100,
                message: message()
            }
            .status(),
            Some(100)
        );
        assert_eq!(
            Error::HttpStatus {
                status: 502,
                body: String::new()
            }
            .status(),
            None
        );
        assert_eq!(Error::invalid_config("x").status(), None);
    }

    /// An error with a message and an optional cause.
    #[derive(Debug)]
    struct Level {
        message: &'static str,
        cause: Option<Box<Level>>,
    }

    impl fmt::Display for Level {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.message)
        }
    }

    impl std::error::Error for Level {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.cause
                .as_deref()
                .map(|cause| cause as &(dyn std::error::Error + 'static))
        }
    }

    fn three_levels() -> Level {
        Level {
            message: "level-one",
            cause: Some(Box::new(Level {
                message: "level-two",
                cause: Some(Box::new(Level {
                    message: "level-three",
                    cause: None,
                })),
            })),
        }
    }

    /// What `anyhow`'s `{:#}` prints: every message of the chain, joined by
    /// `": "`.
    fn alternate_chain(error: &dyn std::error::Error) -> String {
        let mut out = error.to_string();
        let mut next = error.source();
        while let Some(cause) = next {
            out.push_str(": ");
            out.push_str(&cause.to_string());
            next = cause.source();
        }
        out
    }

    #[test]
    fn wrapped_errors_print_each_message_of_the_chain_once() {
        for error in [
            Error::Transport {
                source: Box::new(three_levels()),
            },
            Error::token_source(three_levels()),
            Error::token_store(three_levels()),
        ] {
            let top = error.to_string();
            assert!(top.contains("level-one"), "useful on its own: {top}");
            assert!(!top.contains("level-two"), "{top}");
            let chain = alternate_chain(&error);
            for message in ["level-one", "level-two", "level-three"] {
                assert_eq!(chain.matches(message).count(), 1, "{chain}");
            }
        }
    }

    #[test]
    fn decode_states_path_and_reason_and_has_no_source() {
        let error = crate::http::decode::<Vec<i64>>(br#"[1, "x"]"#).unwrap_err();
        let Error::Decode { path, reason } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(path, "[1]");
        assert_eq!(
            *reason,
            DecodeReason::InvalidType {
                expected: crate::JsonKind::Integer,
                found: crate::JsonKind::String,
            }
        );
        let top = error.to_string();
        assert!(
            top.contains("at `[1]`: expected an integer, found a string;"),
            "{top}"
        );
        assert!(std::error::Error::source(&error).is_none());
    }

    #[test]
    fn error_is_send_sync_static() {
        fn assert_bounds<T: Send + Sync + 'static>() {}
        assert_bounds::<Error>();
    }
}
