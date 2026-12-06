use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::auth::{DynTokenSource, StaticToken, TokenSource};
use crate::raw::Raw;
use crate::{Error, Result};

pub(crate) const DEFAULT_BASE_URL: &str = "https://wbsapi.withings.net";
pub(crate) const DEFAULT_USER_AGENT: &str = concat!("withings/", env!("CARGO_PKG_VERSION"));
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// A client for the Withings API.
///
/// Cloning is cheap (the state is shared behind an `Arc`), and a `Client` can
/// be sent to and shared between tasks. Build one with [`Client::builder`].
///
/// Building a `Client` needs no runtime, but its requests need a Tokio 1.x
/// runtime with IO and time enabled.
///
/// # Panics
///
/// Polling a request future panics outside a Tokio 1.x runtime, and inside
/// one that lacks the IO or the time driver.
#[derive(Clone)]
pub struct Client {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) http: reqwest::Client,
    pub(crate) base_url: String,
    pub(crate) tokens: Box<dyn DynTokenSource>,
}

impl Client {
    /// Starts configuring a client.
    pub fn builder() -> ClientBuilder {
        ClientBuilder::default()
    }

    /// Untyped access to any service and action, returning
    /// `serde_json::Value`.
    pub fn raw(&self) -> Raw {
        Raw::new(self.clone())
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.inner.base_url)
            .finish_non_exhaustive()
    }
}

/// Configures and builds a [`Client`].
///
/// ```no_run
/// use std::time::Duration;
/// use withings::Client;
///
/// let client = Client::builder()
///     .access_token("my-oauth-access-token")
///     .user_agent("my-app/1.0")
///     .timeout(Duration::from_secs(10))
///     .build()?;
/// # Ok::<(), withings::Error>(())
/// ```
#[must_use = "a ClientBuilder does nothing until build() is called"]
pub struct ClientBuilder {
    tokens: Option<Box<dyn DynTokenSource>>,
    base_url: String,
    user_agent: String,
    timeout: Duration,
    connect_timeout: Option<Duration>,
}

impl Default for ClientBuilder {
    fn default() -> Self {
        Self {
            tokens: None,
            base_url: DEFAULT_BASE_URL.to_owned(),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: None,
        }
    }
}

impl ClientBuilder {
    /// Uses a fixed access token. Shorthand for
    /// `token_source(StaticToken::new(token))`.
    pub fn access_token(self, token: impl Into<String>) -> Self {
        self.token_source(StaticToken::new(token))
    }

    /// Uses `source` to obtain (and renew) access tokens. Replaces any
    /// earlier [`access_token`](Self::access_token).
    pub fn token_source(mut self, source: impl TokenSource) -> Self {
        self.tokens = Some(Box::new(source));
        self
    }

    /// Overrides the API origin (default `https://wbsapi.withings.net`), for
    /// tests or proxies. Must be an `http` or `https` URL without query or
    /// fragment; a path prefix is kept.
    pub fn base_url(mut self, base_url: &str) -> Self {
        self.base_url = base_url.to_owned();
        self
    }

    /// Overrides the `User-Agent` header (default `withings/<version>`), for
    /// example `my-app/1.0`.
    pub fn user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    /// Sets the total timeout of each HTTP request (default 30 seconds).
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the timeout for establishing a connection (default: none beyond
    /// [`timeout`](Self::timeout)).
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }

    /// Builds the client.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] if no token source is set, the base URL or
    /// user agent is invalid, or the HTTP client cannot be initialized.
    pub fn build(self) -> Result<Client> {
        let base_url = validate_base_url(&self.base_url)?;
        validate_user_agent(&self.user_agent)?;
        let Some(tokens) = self.tokens else {
            return Err(Error::invalid_config(
                "no access token configured; call ClientBuilder::access_token or \
                 ClientBuilder::token_source",
            ));
        };
        let mut http = reqwest::Client::builder()
            .user_agent(self.user_agent)
            .timeout(self.timeout);
        if let Some(connect_timeout) = self.connect_timeout {
            http = http.connect_timeout(connect_timeout);
        }
        let http = http.build().map_err(|e| {
            Error::invalid_config(format!(
                "the HTTP client could not be initialized ({e}); check the TLS setup of this system"
            ))
        })?;
        Ok(Client {
            inner: Arc::new(Inner {
                http,
                base_url,
                tokens,
            }),
        })
    }
}

impl fmt::Debug for ClientBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientBuilder")
            .field("token_source", &self.tokens.as_ref().map(|_| "<set>"))
            .field("base_url", &self.base_url)
            .field("user_agent", &self.user_agent)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

fn validate_base_url(base_url: &str) -> Result<String> {
    let url = parse_http_url(base_url).map_err(|why| {
        Error::invalid_config(format!(
            "base URL {base_url:?} {why}; pass an http(s) origin such as {DEFAULT_BASE_URL}"
        ))
    })?;
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// Parses an absolute http(s) URL with a host and no credentials, query or
/// fragment; the error says what is wrong with it.
pub(crate) fn parse_http_url(raw: &str) -> std::result::Result<reqwest::Url, &'static str> {
    let url = reqwest::Url::parse(raw).map_err(|_| "is not a valid URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("must use http or https");
    }
    if url.host_str().is_none() {
        return Err("has no host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain credentials");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("must not have a query or fragment");
    }
    Ok(url)
}

pub(crate) fn validate_user_agent(user_agent: &str) -> Result<()> {
    if user_agent.trim().is_empty() {
        return Err(Error::invalid_config(
            "the user agent is empty; pass one that names the application, such as `my-app/1.0`",
        ));
    }
    reqwest::header::HeaderValue::from_str(user_agent).map_err(|_| {
        Error::invalid_config(
            "the user agent is not a valid HTTP header value; use visible ASCII such as `my-app/1.0`",
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_without_token_fails() {
        let err = Client::builder().build().unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { .. }), "{err:?}");
        assert!(err.to_string().contains("access_token"), "{err}");
    }

    #[test]
    fn base_url_is_validated_and_normalized() {
        let ok = |s: &str| validate_base_url(s).unwrap();
        assert_eq!(ok(DEFAULT_BASE_URL), DEFAULT_BASE_URL);
        assert_eq!(ok("https://wbsapi.withings.net/"), DEFAULT_BASE_URL);
        assert_eq!(
            ok("http://127.0.0.1:8080/proxy/"),
            "http://127.0.0.1:8080/proxy"
        );
        for bad in [
            "",
            "wbsapi.withings.net",
            "ftp://wbsapi.withings.net",
            "https://user:pw@wbsapi.withings.net",
            "https://wbsapi.withings.net/?x=1",
            "https://wbsapi.withings.net/#x",
        ] {
            assert!(validate_base_url(bad).is_err(), "accepted {bad:?}");
        }
        let err = Client::builder()
            .access_token("t")
            .base_url("ftp://x")
            .build()
            .unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { .. }), "{err:?}");
    }

    #[test]
    fn user_agent_is_validated() {
        assert!(validate_user_agent(DEFAULT_USER_AGENT).is_ok());
        assert!(validate_user_agent("").is_err());
        assert!(validate_user_agent("bad\nagent").is_err());
        let err = Client::builder()
            .access_token("t")
            .user_agent(" ")
            .build()
            .unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { .. }), "{err:?}");
    }

    #[test]
    fn debug_output_has_no_token() {
        let builder = Client::builder().access_token("very-secret-token");
        assert!(!format!("{builder:?}").contains("very-secret-token"));
        let client = builder.build().unwrap();
        assert!(!format!("{client:?}").contains("very-secret-token"));
    }
}
