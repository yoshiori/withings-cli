//! OAuth2 login, token storage and automatic token refresh.
//!
//! Withings uses the OAuth2 authorization-code flow with the client secret
//! in the token request. This module runs it with a random `state`, stores
//! the resulting tokens, and keeps them fresh for a
//! [`Client`](crate::Client).
//!
//! 1. Register an application in the Withings developer dashboard
//!    (<https://developer.withings.com/dashboard/>) and describe it with
//!    [`App`]. Withings fetches the callback URL to check it, so it must be
//!    reachable from the internet (`localhost` is refused).
//! 2. [`App::authorize`] gives the URL to open in the user's browser.
//! 3. After the user approves, Withings redirects to your redirect URI;
//!    [`parse_redirect`] checks the `state` and extracts the code.
//! 4. [`App::exchange_code`] turns the code into a [`TokenSet`] (the code is
//!    valid for 30 seconds); save it in a [`TokenStore`] such as
//!    [`FileTokenStore`].
//! 5. A [`RefreshingTokenSource`] then supplies access tokens to the
//!    [`Client`](crate::Client) and refreshes them when needed.
//!
//! ```no_run
//! use withings::{Client, ClientSecret};
//! use withings::oauth::{App, FileTokenStore, RefreshingTokenSource, Scope, TokenStore, parse_redirect};
//!
//! # async fn run(read_redirect_from_user: impl Fn() -> String) -> withings::Result<()> {
//! let app = App::new(
//!     "my-client-id",
//!     ClientSecret::new("my-client-secret"),
//!     "https://example.com/withings/callback",
//! )
//! .with_user_agent("my-app/1.0");
//!
//! // Once per user: log in.
//! let login = app.authorize(&[Scope::UserMetrics, Scope::UserActivity])?;
//! println!("Open {}", login.url());
//! let redirect = read_redirect_from_user(); // e.g. pasted from the browser
//! let code = parse_redirect(&redirect, login.state())?;
//! let tokens = app.exchange_code(&code).await?;
//! let store = FileTokenStore::new("/home/me/.config/my-app/withings-tokens.json");
//! store.save(&tokens).await?;
//!
//! // Every run afterwards: use (and refresh) the stored tokens.
//! let client = Client::builder()
//!     .token_source(RefreshingTokenSource::new(app, store))
//!     .user_agent("my-app/1.0")
//!     .build()?;
//! let body = client.raw().call("measure", "getmeas", &[("category", "1")]).await?;
//! # let _ = body;
//! # Ok(()) }
//! ```
//!
//! # What Withings does not offer here
//!
//! - **PKCE.** The API reference documents no `code_challenge` or
//!   `code_verifier` parameter, so none is sent.
//! - **Revoking with the client secret.** The `revoke` action of
//!   `v2/oauth2` needs a signed request (a nonce and an HMAC signature), not
//!   the client secret; this crate does not implement it. To end a login,
//!   delete the stored tokens (the user can also remove the application in
//!   their Withings account).
//!
//! # Security notes
//!
//! - **What is written where.** Only a [`TokenStore`] writes tokens. A
//!   [`FileTokenStore`] writes the user ID, the access token, the refresh
//!   token, the expiry and the scopes as plain JSON to the file you name
//!   (mode `0600`, new parent directories `0700` on Unix; other platforms
//!   rely on the directory's permissions), plus an empty `<file>.lock` next
//!   to it. Serializing a [`TokenSet`] yourself exposes the same secrets.
//! - **Nothing is logged.** Tokens and the client secret are redacted in
//!   `Debug`, have no `Display`, and never appear in errors.
//! - **Refresh tokens rotate.** Each refresh returns a new refresh token and
//!   the old one stops working some hours later, so new tokens must be saved
//!   before anything else; losing them means logging in again.
//!   [`RefreshingTokenSource`] saves before it hands out a token. If you call
//!   [`App::refresh`] yourself, do the same.
//! - **One token file per Withings application and user.** Tokens belong to
//!   one client ID; programs sharing a file must use the same application,
//!   and should go through [`FileTokenStore`] so that its lock keeps them
//!   from refreshing at the same time.

mod app;
mod file_store;
mod redirect;
mod refreshing;
mod scope;
mod state;
mod store;
mod token_set;

pub use crate::auth::{ClientSecret, RefreshToken};
pub use app::App;
pub use file_store::FileTokenStore;
pub use redirect::parse_redirect;
pub use refreshing::RefreshingTokenSource;
pub use scope::Scope;
pub use state::AuthorizationRequest;
pub use store::{MemoryTokenStore, StoreLock, TokenStore};
pub use token_set::TokenSet;

#[cfg(test)]
mod send_sync {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}
    fn assert_send_sync<T: Send + Sync + 'static>() {}

    #[test]
    fn public_types_are_send_and_sync() {
        assert_send_sync::<App>();
        assert_send_sync::<TokenSet>();
        assert_send_sync::<AuthorizationRequest>();
        assert_send_sync::<MemoryTokenStore>();
        assert_send_sync::<FileTokenStore>();
        assert_send_sync::<RefreshingTokenSource<FileTokenStore>>();
        assert_send::<StoreLock>(&StoreLock::none());
    }

    #[test]
    fn request_futures_are_send() {
        // Only constructed, never polled.
        let app = App::new("id", ClientSecret::new("secret"), "https://example.com/cb");
        assert_send(&app.exchange_code("code"));
        assert_send(&app.refresh(&RefreshToken::new("r")));
        let store = FileTokenStore::new("/nonexistent/tokens.json");
        assert_send(&store.load());
        assert_send(&store.lock());
    }
}
