//! Builds the library's `App` and `Client` from the configuration.

use std::time::Duration;

use withings::oauth::{App, FileTokenStore, RefreshingTokenSource};
use withings::{Client, ClientSecret};

use crate::config::{API_BASE_URL, AUTHORIZE_URL, Config, Env, TOKEN_URL};
use crate::error::CliError;

pub const USER_AGENT: &str = concat!("withings-cli/", env!("CARGO_PKG_VERSION"));

/// Withings' OAuth endpoints, used for any override that is not set.
const DEFAULT_AUTHORIZE_URL: &str = "https://account.withings.com/oauth2_user/authorize2";
const DEFAULT_TOKEN_URL: &str = "https://wbsapi.withings.net/v2/oauth2";

/// Refresh this long before the 3-hour access token expires, as the CLI
/// always did, so that a slow request never goes out with a dead token.
const EXPIRY_SKEW: Duration = Duration::from_secs(300);

/// The registered application, with the OAuth endpoint overrides applied.
pub fn app(config: &Config, env: &Env) -> Result<App, CliError> {
    let credentials = &config.credentials;
    let app = App::new(
        credentials.client_id()?,
        ClientSecret::new(credentials.client_secret()?),
        credentials.redirect_uri.clone(),
    )
    .with_user_agent(USER_AGENT);
    let overrides = [AUTHORIZE_URL, TOKEN_URL].map(|key| env.get(key));
    if overrides.iter().all(Option::is_none) {
        return Ok(app);
    }
    let [authorize, token] = overrides;
    Ok(app.with_endpoints(
        authorize.unwrap_or(DEFAULT_AUTHORIZE_URL),
        token.unwrap_or(DEFAULT_TOKEN_URL),
    )?)
}

/// A client for the user's data, refreshing the stored tokens as needed.
pub fn client(config: &Config, env: &Env) -> Result<Client, CliError> {
    let source =
        RefreshingTokenSource::new(app(config, env)?, FileTokenStore::new(config.token_file()))
            .with_expiry_skew(EXPIRY_SKEW);
    let mut builder = Client::builder()
        .token_source(source)
        .user_agent(USER_AGENT);
    if let Some(base_url) = env.get(API_BASE_URL) {
        builder = builder.base_url(base_url);
    }
    Ok(builder.build()?)
}
