use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use super::TokenSet;
use crate::Result;

/// Where a [`RefreshingTokenSource`](super::RefreshingTokenSource) keeps the
/// tokens of one user of one Withings application.
///
/// Because Withings rotates the refresh token on every refresh, the source
/// saves every new token set before using it. Implementations must make
/// `save` durable before returning `Ok`, and should report failures with
/// [`Error::token_store`](crate::Error::token_store).
///
/// If several processes (or several sources) can share the storage, override
/// [`lock`](Self::lock): the source holds the returned guard from reloading
/// the tokens until the refreshed ones are saved, so that only one of them
/// spends the refresh token.
///
/// ```
/// use std::sync::Mutex;
///
/// use withings::oauth::{TokenSet, TokenStore};
/// use withings::{Error, Result};
///
/// /// Keeps the tokens as JSON, as a database row would.
/// #[derive(Default)]
/// struct JsonCell(Mutex<Option<String>>);
///
/// impl TokenStore for JsonCell {
///     async fn load(&self) -> Result<Option<TokenSet>> {
///         let json = self.0.lock().unwrap().clone();
///         json.map(|json| {
///             serde_json::from_str(&json).map_err(|e| {
///                 Error::token_store(format!("stored tokens are unreadable ({e}); log in again"))
///             })
///         })
///         .transpose()
///     }
///
///     async fn save(&self, tokens: &TokenSet) -> Result<()> {
///         let json = serde_json::to_string(tokens).map_err(Error::token_store)?;
///         *self.0.lock().unwrap() = Some(json);
///         Ok(())
///     }
///     // `lock` keeps its default: a single source uses this store.
/// }
/// ```
///
/// `Arc<S>` is a `TokenStore` too, forwarding every method including
/// `lock`. The methods return `impl Future`, so the trait is not
/// dyn-compatible: to choose a store at run time, wrap the candidates in an
/// enum that implements `TokenStore` by delegating to the variant.
pub trait TokenStore: Send + Sync + 'static {
    /// Returns the stored tokens, or `None` if nothing is stored.
    ///
    /// # Errors
    ///
    /// If the storage cannot be read or holds something that is not a
    /// [`TokenSet`], preferably as
    /// [`Error::TokenStore`](crate::Error::TokenStore). Return `Ok(None)`,
    /// not an error, when nothing is stored.
    fn load(&self) -> impl Future<Output = Result<Option<TokenSet>>> + Send;

    /// Stores `tokens`, replacing what was stored before.
    ///
    /// # Errors
    ///
    /// If `tokens` could not be made durable, preferably as
    /// [`Error::TokenStore`](crate::Error::TokenStore). The source then does
    /// not use the tokens.
    fn save(&self, tokens: &TokenSet) -> impl Future<Output = Result<()>> + Send;

    /// Enters an exclusive section shared by everyone using the same storage,
    /// which lasts until the returned [`StoreLock`] is dropped.
    ///
    /// The default does nothing ([`StoreLock::none`]), which is enough when a
    /// single `RefreshingTokenSource` uses the store.
    ///
    /// # Errors
    ///
    /// If the section cannot be entered, preferably as
    /// [`Error::TokenStore`](crate::Error::TokenStore). The default never
    /// fails.
    fn lock(&self) -> impl Future<Output = Result<StoreLock>> + Send {
        async { Ok(StoreLock::none()) }
    }
}

/// Shares one store; every method, including `lock`, is forwarded.
impl<S: TokenStore> TokenStore for Arc<S> {
    fn load(&self) -> impl Future<Output = Result<Option<TokenSet>>> + Send {
        S::load(self)
    }

    fn save(&self, tokens: &TokenSet) -> impl Future<Output = Result<()>> + Send {
        S::save(self, tokens)
    }

    fn lock(&self) -> impl Future<Output = Result<StoreLock>> + Send {
        S::lock(self)
    }
}

/// An exclusive section of a [`TokenStore`], released when dropped.
///
/// It wraps whatever guard the store needs, such as a file lock or a mutex
/// guard.
pub struct StoreLock {
    guard: Option<Box<dyn Send>>,
}

impl StoreLock {
    /// A lock that excludes nothing, for stores used by a single source.
    pub fn none() -> Self {
        Self { guard: None }
    }

    /// Wraps `guard`; the section ends when `guard` is dropped.
    pub fn new(guard: impl Send + 'static) -> Self {
        Self {
            guard: Some(Box::new(guard)),
        }
    }
}

impl fmt::Debug for StoreLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreLock")
            .field("held", &self.guard.is_some())
            .finish()
    }
}

/// A [`TokenStore`] in memory, for tests and short-lived programs.
///
/// Clones share the same tokens and the same lock, so clones handed to
/// several sources behave like one shared store. Nothing survives the
/// process: a refreshed token is lost on exit, and with it the login.
#[derive(Clone, Default)]
pub struct MemoryTokenStore {
    tokens: Arc<Mutex<Option<TokenSet>>>,
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl MemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// A store holding `tokens`.
    pub fn with_tokens(tokens: TokenSet) -> Self {
        let store = Self::new();
        store.set(Some(tokens));
        store
    }

    /// The tokens currently stored.
    pub fn get(&self) -> Option<TokenSet> {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the stored tokens.
    pub fn set(&self, tokens: Option<TokenSet>) {
        *self.tokens.lock().unwrap_or_else(PoisonError::into_inner) = tokens;
    }
}

impl TokenStore for MemoryTokenStore {
    async fn load(&self) -> Result<Option<TokenSet>> {
        Ok(self.get())
    }

    async fn save(&self, tokens: &TokenSet) -> Result<()> {
        self.set(Some(tokens.clone()));
        Ok(())
    }

    async fn lock(&self) -> Result<StoreLock> {
        Ok(StoreLock::new(self.lock.clone().lock_owned().await))
    }
}

impl fmt::Debug for MemoryTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryTokenStore")
            .field("tokens", &self.get())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AccessToken;

    #[tokio::test]
    async fn arc_forwards_every_method_including_lock() {
        let store = Arc::new(MemoryTokenStore::new());
        let tokens = TokenSet::new("1", AccessToken::new("a"), None, None);
        TokenStore::save(&store, &tokens).await.unwrap();
        assert_eq!(TokenStore::load(&store).await.unwrap(), Some(tokens));
        let guard = TokenStore::lock(&store).await.unwrap();
        // The default lock holds nothing; MemoryTokenStore's holds its mutex.
        assert!(format!("{guard:?}").contains("held: true"), "{guard:?}");
        assert!(store.lock.try_lock().is_err(), "the inner lock is not held");
    }
}
