use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

use jiff::Timestamp;
use serde::Deserialize;

use super::state::random_token;
use super::token_set::UserId;
use super::{AuthorizationRequest, Scope, TokenSet};
use crate::auth::{ClientSecret, RefreshToken};
use crate::client::{DEFAULT_TIMEOUT, DEFAULT_USER_AGENT, parse_http_url, validate_user_agent};
use crate::http::{Envelope, STATUS_RATE_LIMITED, post_envelope};
use crate::{AccessToken, Error, Result};

const AUTHORIZE_URL: &str = "https://account.withings.com/oauth2_user/authorize2";
const TOKEN_URL: &str = "https://wbsapi.withings.net/v2/oauth2";
const REQUEST_TOKEN_ACTION: &str = "requesttoken";
/// Withings separates scopes with commas, not spaces.
const SCOPE_SEPARATOR: &str = ",";

/// Token endpoint statuses that mean the refresh token (or the grant behind
/// it) was rejected, so only a new login helps.
///
/// The spec does not say which status an invalid refresh token gets. These
/// are the codes its "Response Status" section (`tags[response_status]` in
/// `spec/openapi.yaml`) files under "Authentication failed": 100..102, 200
/// and 401. Any other status is returned as [`Error::OAuth`] unchanged.
pub(crate) const REFRESH_TOKEN_REJECTED: &[i64] = &[100, 101, 102, 200, 401];

/// An OAuth application registered in the Withings developer dashboard: its
/// credentials and redirect URI.
///
/// `App` runs the steps of Withings' authorization-code flow:
/// [`authorize`](Self::authorize) builds the URL to send the user to,
/// [`exchange_code`](Self::exchange_code) turns the code from the redirect
/// into tokens, and [`refresh`](Self::refresh) renews them. Both token
/// requests are form posts of action `requesttoken` to `v2/oauth2` with the
/// client secret in the form.
///
/// Configuration errors surface where they can be detected:
/// [`with_endpoints`](Self::with_endpoints) rejects an invalid URL itself,
/// while an empty client ID or redirect URI and an invalid user agent are
/// reported by each of those methods as [`Error::InvalidConfig`], before any
/// request is sent.
///
/// `Debug` redacts the client secret. Cloning is cheap enough to do per login.
///
/// # Token request errors
///
/// [`exchange_code`](Self::exchange_code) and [`refresh`](Self::refresh)
/// return [`Error::InvalidConfig`] for the configuration problems above (or if
/// the HTTP client cannot be initialized), [`Error::OAuth`] when Withings
/// answers with a non-zero status, [`Error::RateLimited`] for status 601,
/// [`Error::HttpStatus`] for a non-success HTTP status,
/// [`Error::Transport`] if the request could not be sent, and
/// [`Error::Decode`] if the token response does not match the expected
/// shape.
///
/// # Panics
///
/// Polling the future of a request (`exchange_code`, `refresh`) outside a
/// Tokio 1.x runtime panics.
#[derive(Clone)]
pub struct App {
    client_id: String,
    client_secret: ClientSecret,
    redirect_uri: String,
    user_agent: String,
    timeout: Duration,
    authorize_url: String,
    token_url: String,
    http: OnceLock<reqwest::Client>,
}

impl App {
    /// Describes a registered application. `redirect_uri` must be one of the
    /// callback URLs registered for it.
    ///
    /// The secret is a [`ClientSecret`], not a string, so that it cannot be
    /// swapped with the client ID or the redirect URI by accident (both end
    /// up in the authorization URL the browser opens):
    ///
    /// ```
    /// use withings::ClientSecret;
    /// use withings::oauth::App;
    ///
    /// let app = App::new(
    ///     "my-client-id",
    ///     ClientSecret::new("my-client-secret"),
    ///     "https://example.com/withings/callback",
    /// );
    /// # let _ = app;
    /// ```
    ///
    /// ```compile_fail
    /// let app = withings::oauth::App::new(
    ///     "my-client-id",
    ///     "my-client-secret",
    ///     "https://example.com/withings/callback",
    /// );
    /// ```
    pub fn new(
        client_id: impl Into<String>,
        client_secret: ClientSecret,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret,
            redirect_uri: redirect_uri.into(),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            timeout: DEFAULT_TIMEOUT,
            authorize_url: AUTHORIZE_URL.to_owned(),
            token_url: TOKEN_URL.to_owned(),
            http: OnceLock::new(),
        }
    }

    /// Overrides the `User-Agent` of token requests (default
    /// `withings/<version>`).
    #[must_use = "with_* returns the changed value and leaves the original unchanged"]
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self.http = OnceLock::new();
        self
    }

    /// Sets the total timeout of each token request (default 30 seconds).
    #[must_use = "with_* returns the changed value and leaves the original unchanged"]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self.http = OnceLock::new();
        self
    }

    /// Overrides Withings' OAuth endpoints, for tests or proxies. Each must be
    /// an `http` or `https` URL without credentials, query or fragment.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] naming the first URL that is not such a URL.
    pub fn with_endpoints(mut self, authorize_url: &str, token_url: &str) -> Result<Self> {
        for (name, url, example) in [
            ("authorize", authorize_url, AUTHORIZE_URL),
            ("token", token_url, TOKEN_URL),
        ] {
            parse_http_url(url).map_err(|why| {
                Error::invalid_config(format!(
                    "the {name} URL {url:?} {why}; pass an http(s) URL such as {example}"
                ))
            })?;
        }
        self.authorize_url = authorize_url.to_owned();
        self.token_url = token_url.to_owned();
        Ok(self)
    }

    /// The application's client ID.
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// The redirect URI sent in every request.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Starts a login: builds the URL to send the user to, with a fresh random
    /// `state` (256 bits).
    ///
    /// `scopes` must not be empty (pass [`Scope::ALL`] for everything). Keep
    /// the returned request until the user comes back to the redirect URI.
    ///
    /// Withings documents no PKCE parameters for this flow, so none are sent;
    /// the client secret protects the code exchange.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for an empty client ID or redirect URI, an
    /// invalid user agent, or if the system's random number generator fails;
    /// [`Error::InvalidArgument`] if `scopes` is empty or holds a malformed
    /// scope. Nothing is sent.
    pub fn authorize(&self, scopes: &[Scope]) -> Result<AuthorizationRequest> {
        self.check_config()?;
        let scope = scope_param(scopes)?;
        let state = random_token()?;
        // The URL is the default or was validated by `with_endpoints`.
        let mut url = reqwest::Url::parse(&self.authorize_url).map_err(|e| {
            Error::invalid_config(format!(
                "the authorize URL could not be parsed ({e}); pass a valid one to with_endpoints"
            ))
        })?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("scope", &scope)
            .append_pair("redirect_uri", &self.redirect_uri)
            .append_pair("state", &state);
        // Form encoding writes spaces as `+`; `%20` means a space to every
        // decoder, and a literal `+` has already become `%2B`.
        let url = url.as_str().replace('+', "%20");
        Ok(AuthorizationRequest { url, state })
    }

    /// Exchanges the `code` from the redirect (see
    /// [`parse_redirect`](super::parse_redirect)) for tokens. Withings'
    /// codes are valid for 30 seconds.
    ///
    /// Save the result in a [`TokenStore`](super::TokenStore) right away: it
    /// holds the only refresh token.
    ///
    /// # Errors
    ///
    /// See [token request errors](Self#token-request-errors).
    pub async fn exchange_code(&self, code: &str) -> Result<TokenSet> {
        self.exchange_code_at(code, Timestamp::now()).await
    }

    pub(crate) async fn exchange_code_at(&self, code: &str, now: Timestamp) -> Result<TokenSet> {
        self.token_request(
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.redirect_uri),
            ],
            now,
        )
        .await
    }

    /// Exchanges a refresh token for new tokens.
    ///
    /// Withings rotates the refresh token on every refresh: the returned set
    /// holds a new one, and the old one stops working some hours later. Save
    /// the returned set before anything else.
    /// [`RefreshingTokenSource`](super::RefreshingTokenSource) does this for
    /// you.
    ///
    /// # Errors
    ///
    /// See [token request errors](Self#token-request-errors).
    pub async fn refresh(&self, refresh_token: &RefreshToken) -> Result<TokenSet> {
        self.refresh_at(refresh_token, Timestamp::now()).await
    }

    pub(crate) async fn refresh_at(
        &self,
        refresh_token: &RefreshToken,
        now: Timestamp,
    ) -> Result<TokenSet> {
        self.token_request(
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token.expose_secret()),
            ],
            now,
        )
        .await
    }

    async fn token_request(&self, grant: &[(&str, &str)], now: Timestamp) -> Result<TokenSet> {
        let http = self.http()?;
        let mut form = vec![
            ("action", REQUEST_TOKEN_ACTION),
            ("client_id", self.client_id.as_str()),
            ("client_secret", self.client_secret.expose_secret()),
        ];
        form.extend_from_slice(grant);
        let token: TokenResponse = match post_envelope(http, &self.token_url, None, &form).await? {
            Envelope::Success(token) => token,
            Envelope::Failure {
                status: STATUS_RATE_LIMITED,
                message,
            } => return Err(Error::RateLimited { message }),
            Envelope::Failure { status, message } => {
                return Err(Error::OAuth { status, message });
            }
        };
        let tokens = TokenSet::from_expires_in(
            token.userid.0,
            AccessToken::new(token.access_token),
            token.refresh_token.map(RefreshToken::new),
            token.expires_in,
            now,
        );
        Ok(match token.scope {
            Some(scope) => tokens.with_scope(scope),
            None => tokens,
        })
    }

    fn check_config(&self) -> Result<()> {
        if self.client_id.trim().is_empty() {
            return Err(Error::invalid_config(
                "the OAuth client ID is empty; copy it from the Withings developer dashboard",
            ));
        }
        if self.redirect_uri.trim().is_empty() {
            return Err(Error::invalid_config(
                "the OAuth redirect URI is empty; pass one registered for the application",
            ));
        }
        validate_user_agent(&self.user_agent)
    }

    fn http(&self) -> Result<&reqwest::Client> {
        self.check_config()?;
        if let Some(http) = self.http.get() {
            return Ok(http);
        }
        let http = reqwest::Client::builder()
            .user_agent(&self.user_agent)
            .timeout(self.timeout)
            .build()
            .map_err(|e| {
                Error::invalid_config(format!(
                    "the HTTP client could not be initialized ({e}); check the TLS setup of this system"
                ))
            })?;
        Ok(self.http.get_or_init(|| http))
    }
}

impl fmt::Debug for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("App")
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret)
            .field("redirect_uri", &self.redirect_uri)
            .field("user_agent", &self.user_agent)
            .field("timeout", &self.timeout)
            .field("authorize_url", &self.authorize_url)
            .field("token_url", &self.token_url)
            .finish_non_exhaustive()
    }
}

fn scope_param(scopes: &[Scope]) -> Result<String> {
    if scopes.is_empty() {
        return Err(Error::invalid_argument(
            "no OAuth scopes requested; pass the scopes the application needs, or Scope::ALL",
        ));
    }
    let mut names: Vec<&str> = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let name = scope.as_str();
        if name.is_empty()
            || name.contains(SCOPE_SEPARATOR)
            || name.contains(|c: char| c.is_whitespace() || c.is_control())
        {
            return Err(Error::invalid_argument(format!(
                "the OAuth scope {name:?} is empty or contains a comma or whitespace; pass one \
                 scope per Scope value"
            )));
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names.join(SCOPE_SEPARATOR))
}

/// The `body` of a successful `requesttoken` answer. `csrf_token` and
/// `token_type` are ignored.
#[derive(Deserialize)]
struct TokenResponse {
    userid: UserId,
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(
            "my-client",
            ClientSecret::new("client-secret-value"),
            "https://example.com/withings/callback",
        )
    }

    fn query(url: &str) -> Vec<(String, String)> {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }

    #[test]
    fn authorize_url_has_exactly_the_documented_parameters() {
        let request = app()
            .authorize(&[Scope::UserInfo, Scope::UserMetrics, Scope::UserInfo])
            .unwrap();
        assert!(
            request
                .url()
                .starts_with("https://account.withings.com/oauth2_user/authorize2?"),
            "{}",
            request.url()
        );
        let expected: Vec<(String, String)> = [
            ("response_type", "code"),
            ("client_id", "my-client"),
            ("scope", "user.info,user.metrics"),
            ("redirect_uri", "https://example.com/withings/callback"),
            ("state", request.state()),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        assert_eq!(query(request.url()), expected);
        assert!(!request.url().contains("client-secret-value"));
        assert!(!request.url().contains("code_challenge"));
    }

    #[test]
    fn every_authorize_call_has_a_fresh_high_entropy_state() {
        let app = app();
        let a = app.authorize(Scope::ALL).unwrap();
        let b = app.authorize(Scope::ALL).unwrap();
        assert_ne!(a.state(), b.state());
        // 43 base64url characters carry 258 bits.
        assert!(a.state().len() * 6 >= 256, "{}", a.state());
    }

    #[test]
    fn authorize_rejects_empty_and_malformed_scopes() {
        let err = app().authorize(&[]).unwrap_err();
        assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
        assert!(err.to_string().contains("Scope::ALL"), "{err}");
        for bad in ["user.info,user.metrics", "user.info user.metrics", ""] {
            let err = app().authorize(&[Scope::from(bad)]).unwrap_err();
            assert!(
                matches!(err, Error::InvalidArgument { .. }),
                "{bad:?}: {err:?}"
            );
        }
    }

    #[test]
    fn invalid_endpoints_are_rejected_by_with_endpoints() {
        for (urls, name) in [
            (["not a url", TOKEN_URL], "authorize URL"),
            ([AUTHORIZE_URL, "ftp://example.com/token"], "token URL"),
            ([AUTHORIZE_URL, "https://a.example/t?x=1"], "token URL"),
            ([AUTHORIZE_URL, "https://u:p@a.example/t"], "token URL"),
        ] {
            let err = app().with_endpoints(urls[0], urls[1]).unwrap_err();
            assert!(
                matches!(err, Error::InvalidConfig { .. }),
                "{urls:?}: {err:?}"
            );
            assert!(err.to_string().contains(name), "{err}");
        }
        let app = app()
            .with_endpoints("http://127.0.0.1:1/authorize", "http://127.0.0.1:1/token")
            .unwrap();
        assert!(
            app.authorize(Scope::ALL)
                .unwrap()
                .url()
                .starts_with("http://127.0.0.1:1/authorize?")
        );
    }

    #[test]
    fn invalid_credentials_and_user_agent_are_reported_on_use() {
        let err = app()
            .with_user_agent("bad\nagent")
            .authorize(Scope::ALL)
            .unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { .. }), "{err:?}");
        let err = App::new("", ClientSecret::new("s"), "https://example.com/cb")
            .authorize(Scope::ALL)
            .unwrap_err();
        assert!(err.to_string().contains("client ID"), "{err}");
        let err = App::new("id", ClientSecret::new("s"), " ")
            .authorize(Scope::ALL)
            .unwrap_err();
        assert!(err.to_string().contains("redirect URI"), "{err}");
    }

    #[test]
    fn debug_redacts_the_client_secret() {
        let debug = format!("{:?}", app());
        assert!(!debug.contains("client-secret-value"), "{debug}");
        assert!(debug.contains("my-client"), "{debug}");
    }
}
