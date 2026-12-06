use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::Result;

/// An OAuth2 access token.
///
/// `Debug` prints `AccessToken(REDACTED)` and there is no `Display`, so the
/// token does not end up in logs by accident. Use
/// [`expose_secret`](Self::expose_secret) where the raw value is needed.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    /// Wraps a raw token string.
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// Returns the raw token.
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(REDACTED)")
    }
}

/// Defines a string secret: `Debug` prints `Name(REDACTED)`, there is no
/// `Display`, and the raw value is reachable only through `expose_secret`.
macro_rules! secret_string {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            /// Wraps a raw secret string.
            pub fn new(secret: impl Into<String>) -> Self {
                Self(secret.into())
            }

            /// Returns the raw secret.
            pub fn expose_secret(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(REDACTED)"))
            }
        }
    };
}

secret_string! {
    /// An OAuth2 refresh token.
    ///
    /// Withings rotates refresh tokens: every refresh returns a new one, and
    /// the old one stops working some hours later. `Debug` is redacted and
    /// there is no `Display`.
    RefreshToken
}

secret_string! {
    /// The client secret of an OAuth application.
    ///
    /// `Debug` is redacted and there is no `Display`.
    ClientSecret
}

/// Supplies access tokens to a [`Client`](crate::Client).
///
/// Implement this to plug in token storage and refresh. The client calls
/// [`access_token`](Self::access_token) before every request (including each
/// page of a list), so cache inside the implementation if fetching is
/// expensive.
///
/// To report a failure of your own (a token file that cannot be read, a
/// refresh request that failed), return
/// [`Error::token_source`](crate::Error::token_source).
///
/// ```
/// use std::sync::Arc;
///
/// use withings::{AccessToken, Client, Error, Result, TokenSource};
///
/// /// Reads the token from an environment variable before every request.
/// struct EnvToken;
///
/// impl TokenSource for EnvToken {
///     async fn access_token(&self) -> Result<AccessToken> {
///         std::env::var("MY_WITHINGS_TOKEN")
///             .map(AccessToken::new)
///             .map_err(|e| Error::token_source(format!("MY_WITHINGS_TOKEN: {e}")))
///     }
/// }
///
/// // `Arc<T>` is a `TokenSource` too, so one source can serve several clients.
/// let source = Arc::new(EnvToken);
/// let client = Client::builder().token_source(source.clone()).build()?;
/// # let _ = client;
/// # Ok::<(), Error>(())
/// ```
///
/// The methods return `impl Future`, so the trait is not dyn-compatible:
/// there is no `Box<dyn TokenSource>`. [`Client`](crate::Client) erases the
/// type itself. To choose between sources at run time, wrap them in an enum
/// (or a struct) that implements `TokenSource` by delegating to the variant.
pub trait TokenSource: Send + Sync + 'static {
    /// Returns the token to send with the next request.
    ///
    /// # Errors
    ///
    /// Whatever the implementation reports; the request is not sent and the
    /// error is returned to the caller as is. Use
    /// [`Error::token_source`](crate::Error::token_source) for failures of
    /// your own.
    fn access_token(&self) -> impl Future<Output = Result<AccessToken>> + Send;

    /// Called once after the API rejected `rejected` (envelope status 401).
    ///
    /// Return a different token to have the request retried once; `None` (the
    /// default) surfaces [`Error::Unauthorized`](crate::Error::Unauthorized).
    /// Returning the rejected token again is treated like `None`.
    ///
    /// # Errors
    ///
    /// Whatever the implementation reports; it is returned to the caller in
    /// place of `Unauthorized`.
    fn renew(
        &self,
        rejected: &AccessToken,
    ) -> impl Future<Output = Result<Option<AccessToken>>> + Send {
        let _ = rejected;
        async { Ok(None) }
    }
}

/// Shares one source between several clients; both methods are forwarded.
impl<T: TokenSource> TokenSource for Arc<T> {
    fn access_token(&self) -> impl Future<Output = Result<AccessToken>> + Send {
        T::access_token(self)
    }

    fn renew(
        &self,
        rejected: &AccessToken,
    ) -> impl Future<Output = Result<Option<AccessToken>>> + Send {
        T::renew(self, rejected)
    }
}

/// A [`TokenSource`] that always returns the same token and never renews it.
///
/// [`ClientBuilder::access_token`](crate::ClientBuilder::access_token) is
/// shorthand for `token_source(StaticToken::new(..))`.
#[derive(Clone)]
pub struct StaticToken(AccessToken);

impl StaticToken {
    /// Creates a source that always returns `token`.
    pub fn new(token: impl Into<String>) -> Self {
        Self(AccessToken::new(token))
    }
}

impl fmt::Debug for StaticToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("StaticToken").field(&self.0).finish()
    }
}

impl TokenSource for StaticToken {
    async fn access_token(&self) -> Result<AccessToken> {
        Ok(self.0.clone())
    }
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Object-safe twin of [`TokenSource`], so that `Client` can hold any source
/// without a type parameter. Every `TokenSource` implements it.
pub(crate) trait DynTokenSource: Send + Sync + 'static {
    fn access_token(&self) -> BoxFuture<'_, Result<AccessToken>>;
    fn renew<'a>(&'a self, rejected: &'a AccessToken)
    -> BoxFuture<'a, Result<Option<AccessToken>>>;
}

impl<T: TokenSource> DynTokenSource for T {
    fn access_token(&self) -> BoxFuture<'_, Result<AccessToken>> {
        Box::pin(TokenSource::access_token(self))
    }

    fn renew<'a>(
        &'a self,
        rejected: &'a AccessToken,
    ) -> BoxFuture<'a, Result<Option<AccessToken>>> {
        Box::pin(TokenSource::renew(self, rejected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_token_debug_is_redacted() {
        let token = AccessToken::new("very-secret-token");
        assert_eq!(format!("{token:?}"), "AccessToken(REDACTED)");
        assert_eq!(token.expose_secret(), "very-secret-token");
    }

    #[test]
    fn refresh_token_and_client_secret_debug_is_redacted() {
        let refresh = RefreshToken::new("very-secret-refresh");
        assert_eq!(format!("{refresh:?}"), "RefreshToken(REDACTED)");
        assert_eq!(refresh.expose_secret(), "very-secret-refresh");
        let secret = ClientSecret::new("very-secret-client");
        assert_eq!(format!("{secret:?}"), "ClientSecret(REDACTED)");
        assert_eq!(secret.expose_secret(), "very-secret-client");
    }

    /// Renews to `"renewed"`, unlike the trait's default.
    struct Renewing;

    impl TokenSource for Renewing {
        async fn access_token(&self) -> Result<AccessToken> {
            Ok(AccessToken::new("current"))
        }

        async fn renew(&self, _rejected: &AccessToken) -> Result<Option<AccessToken>> {
            Ok(Some(AccessToken::new("renewed")))
        }
    }

    #[tokio::test]
    async fn arc_forwards_both_methods() {
        let shared = std::sync::Arc::new(Renewing);
        let current = TokenSource::access_token(&shared).await.unwrap();
        assert_eq!(current.expose_secret(), "current");
        let renewed = TokenSource::renew(&shared, &current).await.unwrap();
        assert_eq!(renewed, Some(AccessToken::new("renewed")));
    }

    #[test]
    fn static_token_debug_is_redacted() {
        let source = StaticToken::new("very-secret-token");
        let debug = format!("{source:?}");
        assert!(!debug.contains("very-secret-token"), "{debug}");
    }
}
