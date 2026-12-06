use std::fmt;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::AccessToken;
use crate::auth::RefreshToken;

/// The tokens of one logged-in Withings user: the user's ID, an access
/// token, usually a refresh token, when the access token expires, and the
/// scopes the user granted.
///
/// `Debug` redacts the tokens.
///
/// # Serialization exposes the secrets
///
/// `TokenSet` implements `Serialize` / `Deserialize` so that a
/// [`TokenStore`](super::TokenStore) can persist it, and **the serialized form
/// contains the raw access and refresh tokens**. Write it only to storage that
/// only the user can read (as [`FileTokenStore`](super::FileTokenStore) does),
/// never to logs.
///
/// The JSON shape is stable: a flat object with `userid` (string),
/// `access_token` (string), `refresh_token` (string or `null`), `expires_at`
/// (RFC 3339 UTC timestamp ending in `Z`, with as many fractional-second
/// digits as needed, up to nine and none for whole seconds; or `null`) and
/// `scope` (Withings' comma-separated scope string, or `null`). Missing
/// optional fields read as `null`, and unknown fields are ignored so that
/// later versions can add fields.
///
/// ```json
/// {"userid":"12345","access_token":"...","refresh_token":"...","expires_at":"2026-12-06T00:00:00Z","scope":"user.info,user.metrics"}
/// ```
///
/// Reading also accepts the file the `withings` CLI wrote before it used
/// this crate: `expires_at` as Unix seconds and no `scope`, such as
/// `{"userid":"12345","access_token":"...","refresh_token":"...","expires_at":1765000000}`.
/// A `userid` given as a JSON number is read as its decimal string. Such a
/// file is rewritten in the shape above at the next save.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenSet {
    userid: String,
    access_token: AccessToken,
    refresh_token: Option<RefreshToken>,
    expires_at: Option<Timestamp>,
    scope: Option<String>,
}

impl TokenSet {
    /// Creates a token set, for example from tokens obtained elsewhere.
    /// `userid` is Withings' numeric user ID in decimal.
    pub fn new(
        userid: impl Into<String>,
        access_token: AccessToken,
        refresh_token: Option<RefreshToken>,
        expires_at: Option<Timestamp>,
    ) -> Self {
        Self {
            userid: userid.into(),
            access_token,
            refresh_token,
            expires_at,
            scope: None,
        }
    }

    /// Records the scopes the user granted, as Withings sends them
    /// (comma-separated, such as `user.info,user.metrics`).
    #[must_use = "with_* returns the changed value and leaves the original unchanged"]
    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Builds a token set from a token response received at `now`, which
    /// said the access token lives for `expires_in` seconds.
    pub(crate) fn from_expires_in(
        userid: String,
        access_token: AccessToken,
        refresh_token: Option<RefreshToken>,
        expires_in: Option<u64>,
        now: Timestamp,
    ) -> Self {
        let expires_at = expires_in.and_then(|secs| {
            let secs = i64::try_from(secs).ok()?;
            now.checked_add(SignedDuration::from_secs(secs)).ok()
        });
        Self::new(userid, access_token, refresh_token, expires_at)
    }

    /// Withings' ID of the user, in decimal.
    pub fn userid(&self) -> &str {
        &self.userid
    }

    /// The access token.
    pub fn access_token(&self) -> &AccessToken {
        &self.access_token
    }

    /// The refresh token, if the server issued one.
    pub fn refresh_token(&self) -> Option<&RefreshToken> {
        self.refresh_token.as_ref()
    }

    /// When the access token expires, if known.
    pub fn expires_at(&self) -> Option<Timestamp> {
        self.expires_at
    }

    /// The scopes the user granted, comma-separated as Withings sends them,
    /// if known.
    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    /// Whether the access token has expired at `now`, or will within `skew`.
    ///
    /// A token without a known expiry never counts as expired; the API
    /// rejecting it (status 401) is then the only sign.
    pub fn is_expired_at(&self, now: Timestamp, skew: Duration) -> bool {
        let Some(expires_at) = self.expires_at else {
            return false;
        };
        let skew = SignedDuration::try_from(skew).unwrap_or(SignedDuration::MAX);
        match now.checked_add(skew) {
            Ok(deadline) => deadline >= expires_at,
            Err(_) => true,
        }
    }
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("userid", &self.userid)
            .field("access_token", &self.access_token)
            .field("refresh_token", &self.refresh_token)
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .finish()
    }
}

/// The stored JSON shape. Changing it breaks every token file already
/// written: only add optional fields.
#[derive(Serialize)]
struct StoredRef<'a> {
    userid: &'a str,
    access_token: &'a str,
    refresh_token: Option<&'a str>,
    expires_at: Option<Timestamp>,
    scope: Option<&'a str>,
}

#[derive(Deserialize)]
struct Stored {
    userid: UserId,
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_at: Option<Expiry>,
    #[serde(default)]
    scope: Option<String>,
}

impl Serialize for TokenSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        StoredRef {
            userid: &self.userid,
            access_token: self.access_token.expose_secret(),
            refresh_token: self.refresh_token.as_ref().map(RefreshToken::expose_secret),
            expires_at: self.expires_at,
            scope: self.scope.as_deref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for TokenSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = Stored::deserialize(deserializer)?;
        Ok(Self {
            userid: stored.userid.0,
            access_token: AccessToken::new(stored.access_token),
            refresh_token: stored.refresh_token.map(RefreshToken::new),
            expires_at: stored.expires_at.map(|expiry| expiry.0),
            scope: stored.scope,
        })
    }
}

/// A user ID: Withings sends a number, token files hold a string.
pub(crate) struct UserId(pub(crate) String);

impl<'de> Deserialize<'de> for UserId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UserIdVisitor;

        impl Visitor<'_> for UserIdVisitor {
            type Value = UserId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a user ID as a string or an integer")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<UserId, E> {
                Ok(UserId(v.to_owned()))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<UserId, E> {
                Ok(UserId(v.to_string()))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<UserId, E> {
                Ok(UserId(v.to_string()))
            }
        }

        deserializer.deserialize_any(UserIdVisitor)
    }
}

/// An expiry: RFC 3339, or Unix seconds as the CLI's old token file has it.
struct Expiry(Timestamp);

impl<'de> Deserialize<'de> for Expiry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ExpiryVisitor;

        impl Visitor<'_> for ExpiryVisitor {
            type Value = Expiry;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an RFC 3339 timestamp or Unix seconds")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Expiry, E> {
                v.parse().map(Expiry).map_err(E::custom)
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Expiry, E> {
                Timestamp::from_second(v).map(Expiry).map_err(E::custom)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Expiry, E> {
                let v = i64::try_from(v).map_err(E::custom)?;
                self.visit_i64(v)
            }
        }

        deserializer.deserialize_any(ExpiryVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn full() -> TokenSet {
        TokenSet::new(
            "12345",
            AccessToken::new("access-secret"),
            Some(RefreshToken::new("refresh-secret")),
            Some(ts("2026-12-06T00:00:00Z")),
        )
        .with_scope("user.info,user.metrics")
    }

    #[test]
    fn expires_at_is_now_plus_expires_in() {
        let now = ts("2026-12-05T12:00:00Z");
        let set =
            TokenSet::from_expires_in("1".into(), AccessToken::new("a"), None, Some(10_800), now);
        assert_eq!(set.expires_at(), Some(ts("2026-12-05T15:00:00Z")));
        let set = TokenSet::from_expires_in("1".into(), AccessToken::new("a"), None, None, now);
        assert_eq!(set.expires_at(), None);
        let set =
            TokenSet::from_expires_in("1".into(), AccessToken::new("a"), None, Some(u64::MAX), now);
        assert_eq!(set.expires_at(), None, "an absurd expires_in is ignored");
    }

    #[test]
    fn is_expired_at_honours_the_skew() {
        let set = full();
        let skew = Duration::from_secs(60);
        assert!(!set.is_expired_at(ts("2026-12-05T23:58:59Z"), skew));
        assert!(set.is_expired_at(ts("2026-12-05T23:59:00Z"), skew));
        assert!(set.is_expired_at(ts("2026-12-06T00:00:00Z"), Duration::ZERO));
        assert!(!set.is_expired_at(ts("2026-12-05T23:59:59Z"), Duration::ZERO));
        assert!(set.is_expired_at(ts("2027-01-01T00:00:00Z"), skew));
        assert!(set.is_expired_at(ts("2026-12-05T00:00:00Z"), Duration::MAX));
    }

    #[test]
    fn unknown_expiry_never_expires() {
        let set = TokenSet::new("1", AccessToken::new("a"), None, None);
        assert!(!set.is_expired_at(Timestamp::MAX, Duration::from_secs(60)));
    }

    #[test]
    fn debug_is_redacted() {
        let debug = format!("{:?}", full());
        assert!(!debug.contains("access-secret"), "{debug}");
        assert!(!debug.contains("refresh-secret"), "{debug}");
        assert!(debug.contains("2026-12-06T00:00:00Z"), "{debug}");
    }

    #[test]
    fn stored_json_shape_is_pinned() {
        assert_eq!(
            serde_json::to_string(&full()).unwrap(),
            r#"{"userid":"12345","access_token":"access-secret","refresh_token":"refresh-secret","expires_at":"2026-12-06T00:00:00Z","scope":"user.info,user.metrics"}"#
        );
        let minimal = TokenSet::new("1", AccessToken::new("a"), None, None);
        assert_eq!(
            serde_json::to_string(&minimal).unwrap(),
            r#"{"userid":"1","access_token":"a","refresh_token":null,"expires_at":null,"scope":null}"#
        );
    }

    #[test]
    fn the_cli_token_file_written_before_this_crate_is_read() {
        // `Tokens` in the CLI's oauth.rs: userid a string, expires_at Unix
        // seconds, no scope.
        let legacy =
            r#"{"userid":"12345","access_token":"a","refresh_token":"r","expires_at":1765000000}"#;
        let set: TokenSet = serde_json::from_str(legacy).unwrap();
        assert_eq!(
            set,
            TokenSet::new(
                "12345",
                AccessToken::new("a"),
                Some(RefreshToken::new("r")),
                Some(Timestamp::from_second(1_765_000_000).unwrap()),
            )
        );
        // The next save writes the current shape.
        assert_eq!(
            serde_json::to_string(&set).unwrap(),
            r#"{"userid":"12345","access_token":"a","refresh_token":"r","expires_at":"2025-12-06T05:46:40Z","scope":null}"#
        );
        let numeric: TokenSet =
            serde_json::from_value(json!({"userid": 12345, "access_token": "a"})).unwrap();
        assert_eq!(numeric.userid(), "12345");
    }

    #[test]
    fn fractional_expiry_is_stored_with_its_fraction() {
        // `expires_at` is `Timestamp::now()` plus whole seconds, so stored
        // values carry the clock's fraction.
        let set = TokenSet::new(
            "1",
            AccessToken::new("a"),
            None,
            Some(ts("2026-12-06T00:00:00.123456789Z")),
        );
        let json = serde_json::to_string(&set).unwrap();
        assert!(
            json.contains(r#""expires_at":"2026-12-06T00:00:00.123456789Z""#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<TokenSet>(&json).unwrap(), set);
    }

    #[test]
    fn json_round_trips_and_ignores_unknown_fields() {
        let json = serde_json::to_value(full()).unwrap();
        assert_eq!(serde_json::from_value::<TokenSet>(json).unwrap(), full());
        let mut extended = serde_json::to_value(full()).unwrap();
        extended["csrf_token"] = json!("ignored");
        extended["written_by"] = json!({"name": "a later version"});
        assert_eq!(
            serde_json::from_value::<TokenSet>(extended).unwrap(),
            full()
        );
        let minimal: TokenSet =
            serde_json::from_value(json!({"userid": "1", "access_token": "a"})).unwrap();
        assert_eq!(
            minimal,
            TokenSet::new("1", AccessToken::new("a"), None, None)
        );
    }

    #[test]
    fn json_without_access_token_or_userid_or_with_a_bad_expiry_is_rejected() {
        for bad in [
            json!({"userid": "1", "refresh_token": "r"}),
            json!({"access_token": "a"}),
            json!({"userid": "1", "access_token": "a", "expires_at": "soon"}),
            json!({"userid": "1", "access_token": "a", "expires_at": true}),
            json!({"userid": true, "access_token": "a"}),
        ] {
            assert!(
                serde_json::from_value::<TokenSet>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }
}
