use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::app::REFRESH_TOKEN_REJECTED;
use super::{App, TokenSet, TokenStore};
use crate::{AccessToken, Error, ReauthReason, Result, TokenSource};

/// Refresh this long before the recorded expiry, so that a token does not
/// expire between being handed out and reaching Withings.
const DEFAULT_EXPIRY_SKEW: Duration = Duration::from_secs(60);

type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// A [`TokenSource`] that reads tokens from a [`TokenStore`] and refreshes
/// them through an [`App`] when they expire or Withings rejects them.
///
/// Pass it to [`ClientBuilder::token_source`](crate::ClientBuilder::token_source).
///
/// # Guarantees
///
/// - **At most one refresh at a time.** Calls on one source are serialized,
///   and the refresh itself runs inside the store's
///   [`lock`](TokenStore::lock), after reloading the store: if another source
///   or process refreshed meanwhile, its tokens are used without a request.
/// - **Saved before used.** Withings rotates the refresh token on every
///   refresh, so new tokens are saved before the access token is handed out. If saving fails,
///   the error is returned and the new tokens are kept in memory; the next
///   call retries the save instead of spending the (already used) refresh
///   token again.
/// - **Not lost to cancellation.** The refresh and the save run in a spawned
///   task, so dropping a request future (a timeout, `select!`) mid-refresh
///   does not drop the new tokens.
/// - A token stored without an expiry is used until the API answers status 401,
///   which forces a refresh ([`renew`](TokenSource::renew)).
///
/// # Errors
///
/// Nothing stored, no refresh token, or a refresh token Withings rejects with
/// an "Authentication failed" status (100 to 102, 200 or 401; see
/// [`ReauthReason::RefreshTokenRejected`]) give [`Error::ReauthRequired`]:
/// run the login flow again.
/// Other refresh failures (network, server errors) are returned unchanged and
/// leave the stored tokens as they were. Errors of the store's `load`, `save`
/// and `lock` are returned as they are.
///
/// # Panics
///
/// Loading or refreshing the tokens runs in a spawned Tokio task, so
/// [`access_token`](TokenSource::access_token) and
/// [`renew`](TokenSource::renew) panic outside a Tokio 1.x runtime whenever
/// they have to load or refresh, which the first call always does.
pub struct RefreshingTokenSource<S: TokenStore> {
    shared: Arc<Shared<S>>,
    state: Arc<Mutex<State>>,
    skew: Duration,
    clock: Clock,
}

struct Shared<S> {
    app: App,
    store: S,
}

#[derive(Default)]
struct State {
    /// The tokens last loaded or saved.
    current: Option<TokenSet>,
    /// Refreshed tokens whose save failed; they must be saved before use.
    unsaved: Option<TokenSet>,
}

impl<S: TokenStore> RefreshingTokenSource<S> {
    /// Creates a source that refreshes through `app` and persists to `store`.
    ///
    /// Nothing is loaded until the first request.
    pub fn new(app: App, store: S) -> Self {
        Self {
            shared: Arc::new(Shared { app, store }),
            state: Arc::new(Mutex::new(State::default())),
            skew: DEFAULT_EXPIRY_SKEW,
            clock: Arc::new(Timestamp::now),
        }
    }

    /// Refreshes once the access token expires within `skew` (default 60
    /// seconds).
    #[must_use = "with_* returns the changed value and leaves the original unchanged"]
    pub fn with_expiry_skew(mut self, skew: Duration) -> Self {
        self.skew = skew;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_clock(
        mut self,
        clock: impl Fn() -> Timestamp + Send + Sync + 'static,
    ) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// The cached access token if it can be used without touching the store.
    fn cached(&self, state: &State, rejected: Option<&AccessToken>) -> Option<AccessToken> {
        if state.unsaved.is_some() {
            return None;
        }
        let current = state.current.as_ref()?;
        usable(current, rejected, (self.clock)(), self.skew).then(|| current.access_token().clone())
    }

    async fn obtain(&self, rejected: Option<&AccessToken>) -> Result<AccessToken> {
        let state = self.state.clone().lock_owned().await;
        if let Some(token) = self.cached(&state, rejected) {
            return Ok(token);
        }
        let refresh = Refresh {
            shared: self.shared.clone(),
            skew: self.skew,
            clock: self.clock.clone(),
            rejected: rejected.cloned(),
        };
        // A spawned task finishes even if this future is dropped, so a token
        // set obtained by spending the refresh token always gets saved.
        match tokio::spawn(refresh.run(state)).await {
            Ok(result) => result,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(Error::token_source(format!(
                "the token refresh task was cancelled ({e}); the runtime is shutting down, \
                 retry in a running program"
            ))),
        }
    }
}

impl<S: TokenStore> TokenSource for RefreshingTokenSource<S> {
    async fn access_token(&self) -> Result<AccessToken> {
        self.obtain(None).await
    }

    async fn renew(&self, rejected: &AccessToken) -> Result<Option<AccessToken>> {
        self.obtain(Some(rejected)).await.map(Some)
    }
}

/// Clones share the cached tokens and serialize their refreshes like one
/// source, whatever the store's [`lock`](TokenStore::lock) does. The store
/// itself need not be `Clone`.
impl<S: TokenStore> Clone for RefreshingTokenSource<S> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            state: self.state.clone(),
            skew: self.skew,
            clock: self.clock.clone(),
        }
    }
}

impl<S: TokenStore> fmt::Debug for RefreshingTokenSource<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefreshingTokenSource")
            .field("app", &self.shared.app)
            .field("skew", &self.skew)
            .finish_non_exhaustive()
    }
}

/// Whether `tokens` can be handed out: not expiring within `skew`, and not
/// the token the API just rejected.
fn usable(
    tokens: &TokenSet,
    rejected: Option<&AccessToken>,
    now: Timestamp,
    skew: Duration,
) -> bool {
    !tokens.is_expired_at(now, skew) && rejected.is_none_or(|r| tokens.access_token() != r)
}

/// The critical section: runs with the in-process lock held, and takes the
/// store's lock for its whole duration.
struct Refresh<S> {
    shared: Arc<Shared<S>>,
    skew: Duration,
    clock: Clock,
    rejected: Option<AccessToken>,
}

impl<S: TokenStore> Refresh<S> {
    async fn run(self, mut state: OwnedMutexGuard<State>) -> Result<AccessToken> {
        let store = &self.shared.store;
        let _store_lock = store.lock().await?;

        if let Some(unsaved) = state.unsaved.take() {
            if let Err(e) = store.save(&unsaved).await {
                state.unsaved = Some(unsaved);
                return Err(e);
            }
            state.current = Some(unsaved);
        }

        // Reload under the lock: another process may have refreshed already,
        // and then our refresh token is spent.
        let Some(stored) = store.load().await? else {
            state.current = None;
            return Err(Error::reauth_required(
                ReauthReason::NoTokensStored,
                "no tokens are stored",
            ));
        };
        if self.usable(&stored) {
            return Ok(adopt(&mut state, stored));
        }
        let Some(refresh_token) = stored.refresh_token().cloned() else {
            return Err(Error::reauth_required(
                ReauthReason::NoRefreshToken,
                "the access token has expired and no refresh token is stored",
            ));
        };

        match self
            .shared
            .app
            .refresh_at(&refresh_token, (self.clock)())
            .await
        {
            Ok(refreshed) => {
                // The old refresh token is spent: persist the new one before
                // anything else.
                if let Err(e) = store.save(&refreshed).await {
                    state.unsaved = Some(refreshed);
                    return Err(e);
                }
                Ok(adopt(&mut state, refreshed))
            }
            Err(Error::OAuth { status, message }) if REFRESH_TOKEN_REJECTED.contains(&status) => {
                // A store without a working lock may have been rotated by
                // another process between our load and our request.
                if let Some(latest) = store.load().await?
                    && latest != stored
                    && self.usable(&latest)
                {
                    return Ok(adopt(&mut state, latest));
                }
                Err(Error::reauth_required(
                    ReauthReason::RefreshTokenRejected,
                    format!(
                        "Withings rejected the stored refresh token (status {status}: {message})"
                    ),
                ))
            }
            Err(e) => Err(e),
        }
    }

    fn usable(&self, tokens: &TokenSet) -> bool {
        usable(tokens, self.rejected.as_ref(), (self.clock)(), self.skew)
    }
}

fn adopt(state: &mut State, tokens: TokenSet) -> AccessToken {
    let token = tokens.access_token().clone();
    state.current = Some(tokens);
    token
}

#[cfg(test)]
mod tests;
