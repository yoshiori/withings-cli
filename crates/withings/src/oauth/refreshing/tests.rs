//! `RefreshingTokenSource` against a mock token endpoint, with a fake clock.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use jiff::SignedDuration;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Match, Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::auth::{ClientSecret, RefreshToken};
use crate::oauth::{FileTokenStore, MemoryTokenStore};
use crate::{Client, ReauthReason};

const TOKEN_PATH: &str = "/v2/oauth2";
const MEASURE_PATH: &str = "/measure";
const USERID: &str = "12345";

fn now() -> Timestamp {
    "2026-12-05T12:00:00Z".parse().unwrap()
}

fn tokens(access: &str, refresh: Option<&str>, expires_at: Option<Timestamp>) -> TokenSet {
    TokenSet::new(
        USERID,
        AccessToken::new(access),
        refresh.map(RefreshToken::new),
        expires_at,
    )
}

fn expires_in(seconds: i64) -> Option<Timestamp> {
    Some(now() + SignedDuration::from_secs(seconds))
}

/// A clock the test moves by hand.
#[derive(Clone)]
struct FakeClock(Arc<Mutex<Timestamp>>);

impl FakeClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(now())))
    }

    fn advance(&self, seconds: i64) {
        let mut now = self.0.lock().unwrap();
        *now += SignedDuration::from_secs(seconds);
    }

    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

fn app(server: &MockServer) -> App {
    let uri = server.uri();
    App::new(
        "client-id",
        ClientSecret::new("client-secret"),
        "https://example.com/cb",
    )
    .with_endpoints(
        &format!("{uri}/oauth2_user/authorize2"),
        &format!("{uri}{TOKEN_PATH}"),
    )
    .expect("valid test endpoints")
}

fn source<S: TokenStore>(
    server: &MockServer,
    store: S,
    clock: &FakeClock,
) -> RefreshingTokenSource<S> {
    let clock = clock.clone();
    RefreshingTokenSource::new(app(server), store).with_clock(move || clock.now())
}

fn token_response(access: &str, refresh: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "status": 0,
        "body": {
            "userid": 12345,
            "access_token": access,
            "refresh_token": refresh,
            "expires_in": 3600,
            "token_type": "Bearer",
        }
    }))
}

/// Matches a form body that has `name=value` among its fields.
struct FormField(&'static str, String);

impl Match for FormField {
    fn matches(&self, request: &Request) -> bool {
        let Ok(body) = std::str::from_utf8(&request.body) else {
            return false;
        };
        reqwest::Url::parse(&format!("http://form/?{body}"))
            .is_ok_and(|url| url.query_pairs().any(|(k, v)| k == self.0 && v == *self.1))
    }
}

/// Answers a refresh with `old_refresh` by issuing `new_access` / `new_refresh`.
fn refresh_mock(old_refresh: &str, new_access: &str, new_refresh: &str) -> Mock {
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .and(FormField("action", "requesttoken".to_owned()))
        .and(FormField("grant_type", "refresh_token".to_owned()))
        .and(FormField("refresh_token", old_refresh.to_owned()))
        .respond_with(token_response(new_access, new_refresh))
}

/// A token endpoint answer with an "Authentication failed" status (the
/// family the spec gives no finer meaning for).
fn refresh_token_rejected() -> ResponseTemplate {
    rejected_with(401)
}

fn rejected_with(status: i64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "status": status,
        "body": {},
        "error": "Authentication failed (fake test message)"
    }))
}
async fn token_requests(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == TOKEN_PATH)
        .count()
}

/// Refresh bugs tend to deadlock; fail the test instead of hanging.
async fn within_test_timeout<T>(future: impl std::future::Future<Output = T>) -> T {
    const TEST_TIMEOUT: Duration = Duration::from_secs(5);
    tokio::time::timeout(TEST_TIMEOUT, future)
        .await
        .expect("did not finish in time; is it deadlocked?")
}

async fn access(source: &impl TokenSource) -> Result<String> {
    within_test_timeout(source.access_token())
        .await
        .map(|t| t.expose_secret().to_owned())
}

/// A store whose `lock` excludes nothing, like a store that cannot lock.
#[derive(Clone, Default)]
struct UnlockedStore(MemoryTokenStore);

impl TokenStore for UnlockedStore {
    async fn load(&self) -> Result<Option<TokenSet>> {
        self.0.load().await
    }

    async fn save(&self, tokens: &TokenSet) -> Result<()> {
        self.0.save(tokens).await
    }
}

/// A store whose `save` fails while `failing` is set.
#[derive(Clone)]
struct FlakyStore {
    inner: MemoryTokenStore,
    failing: Arc<AtomicBool>,
}

impl TokenStore for FlakyStore {
    async fn load(&self) -> Result<Option<TokenSet>> {
        self.inner.load().await
    }

    async fn save(&self, tokens: &TokenSet) -> Result<()> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(Error::token_store("disk full"));
        }
        self.inner.save(tokens).await
    }
}

#[tokio::test]
async fn fresh_tokens_are_served_without_requests() {
    let server = MockServer::start().await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600)));
    let source = source(&server, store, &clock);

    assert_eq!(access(&source).await.unwrap(), "a0");
    clock.advance(3600 - 61);
    assert_eq!(access(&source).await.unwrap(), "a0");

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn token_expiring_within_the_skew_is_refreshed_once_and_saved() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(30)));
    let source = source(&server, store.clone(), &clock);

    assert_eq!(access(&source).await.unwrap(), "a1");
    assert_eq!(access(&source).await.unwrap(), "a1");

    assert_eq!(
        store.get(),
        Some(tokens("a1", Some("r1"), expires_in(3600)))
    );
}

#[tokio::test]
async fn custom_skew_is_honoured() {
    let server = MockServer::start().await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(30)));
    let source = source(&server, store, &clock).with_expiry_skew(Duration::from_secs(10));

    assert_eq!(access(&source).await.unwrap(), "a0");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn concurrent_calls_on_an_expired_token_refresh_once() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(token_response("a1", "r1").set_delay(Duration::from_millis(50)))
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    // A store without a lock: only the source's own serialization can
    // prevent parallel refreshes.
    let store = UnlockedStore::default();
    store.0.set(Some(tokens("a0", Some("r0"), expires_in(-1))));
    let source = Arc::new(source(&server, store, &clock));

    let calls: Vec<_> = (0..20)
        .map(|_| {
            let source = source.clone();
            tokio::spawn(async move { access(&*source).await })
        })
        .collect();
    for call in calls {
        assert_eq!(call.await.unwrap().unwrap(), "a1");
    }
}

#[tokio::test]
async fn new_tokens_are_saved_before_use_and_a_failed_save_is_retried_without_refreshing() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = FlakyStore {
        inner: MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(-1))),
        failing: Arc::new(AtomicBool::new(true)),
    };
    let source = source(&server, store.clone(), &clock);

    let err = access(&source).await.unwrap_err();
    assert!(matches!(err, Error::TokenStore { .. }), "{err:?}");
    let err = access(&source).await.unwrap_err();
    assert!(matches!(err, Error::TokenStore { .. }), "{err:?}");
    assert_eq!(token_requests(&server).await, 1);
    assert_eq!(
        store.inner.get(),
        Some(tokens("a0", Some("r0"), expires_in(-1)))
    );

    store.failing.store(false, Ordering::SeqCst);
    assert_eq!(access(&source).await.unwrap(), "a1");
    assert_eq!(
        store.inner.get(),
        Some(tokens("a1", Some("r1"), expires_in(3600)))
    );
    assert_eq!(token_requests(&server).await, 1);
}

#[tokio::test]
async fn renew_also_retries_a_failed_save_first() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = FlakyStore {
        inner: MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600))),
        failing: Arc::new(AtomicBool::new(true)),
    };
    let source = source(&server, store.clone(), &clock);
    let a0 = AccessToken::new("a0");

    let err = within_test_timeout(source.renew(&a0)).await.unwrap_err();
    assert!(matches!(err, Error::TokenStore { .. }), "{err:?}");
    store.failing.store(false, Ordering::SeqCst);
    let renewed = within_test_timeout(source.renew(&a0)).await.unwrap();

    assert_eq!(renewed, Some(AccessToken::new("a1")));
    assert_eq!(
        store.inner.get(),
        Some(tokens("a1", Some("r1"), expires_in(3600)))
    );
}

#[tokio::test]
async fn a_refresh_interrupted_by_cancellation_is_still_saved() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(token_response("a1", "r1").set_delay(Duration::from_millis(300)))
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(-1)));
    let source = source(&server, store.clone(), &clock);

    let cancelled = tokio::time::timeout(Duration::from_millis(50), source.access_token()).await;
    assert!(cancelled.is_err(), "the refresh should still be in flight");

    assert_eq!(access(&source).await.unwrap(), "a1");
    assert_eq!(
        store.get(),
        Some(tokens("a1", Some("r1"), expires_in(3600)))
    );
}

#[tokio::test]
async fn a_rejected_refresh_token_requires_a_new_login_and_keeps_the_store() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .respond_with(refresh_token_rejected())
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let stored = tokens("a0", Some("r0"), expires_in(-1));
    let store = MemoryTokenStore::with_tokens(stored.clone());
    let source = source(&server, store.clone(), &clock);

    let err = access(&source).await.unwrap_err();

    assert!(
        matches!(
            err,
            Error::ReauthRequired {
                reason: ReauthReason::RefreshTokenRejected,
                ..
            }
        ),
        "{err:?}"
    );
    let message = err.to_string();
    assert!(message.contains("status 401"), "{message}");
    assert!(message.contains("login flow again"), "{message}");
    assert!(!message.contains("r0"), "{message}");
    assert_eq!(store.get(), Some(stored));
}

/// Plays "another process": rotates the store while our refresh is in
/// flight, then rejects our (now spent) refresh token.
struct RotateThenReject {
    store: MemoryTokenStore,
    rotated: TokenSet,
}

impl Respond for RotateThenReject {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.store.set(Some(self.rotated.clone()));
        refresh_token_rejected()
    }
}

#[tokio::test]
async fn a_rejected_refresh_token_after_another_process_rotated_adopts_its_tokens() {
    let server = MockServer::start().await;
    let shared = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(-1)));
    Mock::given(path(TOKEN_PATH))
        .respond_with(RotateThenReject {
            store: shared.clone(),
            rotated: tokens("a9", Some("r9"), expires_in(3600)),
        })
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    // The other process does not take the lock, as with a store that has none.
    let source = source(&server, UnlockedStore(shared.clone()), &clock);

    assert_eq!(access(&source).await.unwrap(), "a9");
    assert_eq!(
        shared.get(),
        Some(tokens("a9", Some("r9"), expires_in(3600)))
    );
}

#[tokio::test]
async fn other_refresh_errors_propagate_and_keep_the_store() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(503).set_body_string("upstream unavailable"))
        .expect(2)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let stored = tokens("a0", Some("r0"), expires_in(-1));
    let store = MemoryTokenStore::with_tokens(stored.clone());
    let source = source(&server, store.clone(), &clock);

    let err = access(&source).await.unwrap_err();
    assert!(
        matches!(err, Error::HttpStatus { status: 503, .. }),
        "{err:?}"
    );
    // Nothing was spent, so the next call tries the refresh again.
    let err = access(&source).await.unwrap_err();
    assert!(
        matches!(err, Error::HttpStatus { status: 503, .. }),
        "{err:?}"
    );
    assert_eq!(store.get(), Some(stored));
}

#[tokio::test]
async fn only_authentication_failed_statuses_count_as_a_rejected_refresh_token() {
    for status in [100, 101, 102, 200, 401] {
        let server = MockServer::start().await;
        Mock::given(path(TOKEN_PATH))
            .respond_with(rejected_with(status))
            .mount(&server)
            .await;
        let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(-1)));
        let err = access(&source(&server, store, &FakeClock::new()))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                Error::ReauthRequired {
                    reason: ReauthReason::RefreshTokenRejected,
                    ..
                }
            ),
            "{status}: {err:?}"
        );
    }
    // Statuses outside that family (here "Invalid params" and the rate
    // limit) are returned as they are, and the store is kept for a retry.
    for (status, rate_limited) in [(503, false), (601, true)] {
        let server = MockServer::start().await;
        Mock::given(path(TOKEN_PATH))
            .respond_with(rejected_with(status))
            .mount(&server)
            .await;
        let stored = tokens("a0", Some("r0"), expires_in(-1));
        let store = MemoryTokenStore::with_tokens(stored.clone());
        let err = access(&source(&server, store.clone(), &FakeClock::new()))
            .await
            .unwrap_err();
        if rate_limited {
            assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
        } else {
            assert!(
                matches!(err, Error::OAuth { status: s, .. } if s == status),
                "{err:?}"
            );
        }
        assert_eq!(store.get(), Some(stored));
    }
}

#[tokio::test]
async fn missing_tokens_or_refresh_token_require_a_new_login() {
    let server = MockServer::start().await;
    let clock = FakeClock::new();

    let err = access(&source(&server, MemoryTokenStore::new(), &clock))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::ReauthRequired {
                reason: ReauthReason::NoTokensStored,
                ..
            }
        ),
        "{err:?}"
    );
    assert!(err.to_string().contains("no tokens are stored"), "{err}");

    let store = MemoryTokenStore::with_tokens(tokens("a0", None, expires_in(-1)));
    let err = access(&source(&server, store, &clock)).await.unwrap_err();
    assert!(
        matches!(
            err,
            Error::ReauthRequired {
                reason: ReauthReason::NoRefreshToken,
                ..
            }
        ),
        "{err:?}"
    );
    assert!(err.to_string().contains("no refresh token"), "{err}");

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn tokens_without_expiry_are_used_until_rejected() {
    let server = MockServer::start().await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), None));
    let source = source(&server, store, &clock);

    clock.advance(10 * 365 * 24 * 3600);
    assert_eq!(access(&source).await.unwrap(), "a0");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn renew_forces_a_refresh_even_far_from_expiry() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600)));
    let source = source(&server, store.clone(), &clock);
    assert_eq!(access(&source).await.unwrap(), "a0");

    let renewed = within_test_timeout(source.renew(&AccessToken::new("a0")))
        .await
        .unwrap();

    assert_eq!(renewed, Some(AccessToken::new("a1")));
    assert_eq!(access(&source).await.unwrap(), "a1");
    assert_eq!(
        store.get(),
        Some(tokens("a1", Some("r1"), expires_in(3600)))
    );
}

#[tokio::test]
async fn renew_after_another_task_renewed_does_not_refresh_again() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600)));
    let source = source(&server, store, &clock);
    let a0 = AccessToken::new("a0");

    let (first, second) =
        within_test_timeout(async { tokio::join!(source.renew(&a0), source.renew(&a0)) }).await;
    assert_eq!(first.unwrap(), Some(AccessToken::new("a1")));
    assert_eq!(second.unwrap(), Some(AccessToken::new("a1")));
    let third = within_test_timeout(source.renew(&a0)).await.unwrap();
    assert_eq!(third, Some(AccessToken::new("a1")));
}

#[tokio::test]
async fn sources_sharing_a_store_reload_it_instead_of_spending_the_refresh_token_twice() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600)));
    let first = source(&server, store.clone(), &clock);
    let second = source(&server, store.clone(), &clock);
    // Both have the same tokens cached...
    assert_eq!(access(&first).await.unwrap(), "a0");
    assert_eq!(access(&second).await.unwrap(), "a0");

    // ...until they expire and the first one refreshes.
    clock.advance(3600);
    assert_eq!(access(&first).await.unwrap(), "a1");
    assert_eq!(access(&second).await.unwrap(), "a1");

    // The same holds for renew after a 401.
    let renewed = within_test_timeout(second.renew(&AccessToken::new("a0")))
        .await
        .unwrap();
    assert_eq!(renewed, Some(AccessToken::new("a1")));
}

#[tokio::test]
async fn clones_refresh_once_even_with_a_store_that_cannot_lock() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(token_response("a1", "r1").set_delay(Duration::from_millis(100)))
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    // Without a store lock, only the state the clones share can keep them
    // from spending the refresh token twice.
    let store = UnlockedStore::default();
    store
        .0
        .set(Some(tokens("a0", Some("r0"), expires_in(3600))));
    let first = source(&server, store, &clock);
    let second = first.clone();
    clock.advance(3600);

    let (a, b) =
        within_test_timeout(async { tokio::join!(first.access_token(), second.access_token()) })
            .await;
    assert_eq!(a.unwrap(), AccessToken::new("a1"));
    assert_eq!(b.unwrap(), AccessToken::new("a1"));
    let renewed = within_test_timeout(second.renew(&AccessToken::new("a0")))
        .await
        .unwrap();
    assert_eq!(renewed, Some(AccessToken::new("a1")));
    assert_eq!(token_requests(&server).await, 1);
}

#[tokio::test]
async fn sources_sharing_a_store_renew_once_after_a_401() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600)));
    let first = source(&server, store.clone(), &clock);
    let second = source(&server, store, &clock);
    assert_eq!(access(&first).await.unwrap(), "a0");
    assert_eq!(access(&second).await.unwrap(), "a0");
    let a0 = AccessToken::new("a0");

    let renewed = within_test_timeout(first.renew(&a0)).await.unwrap();
    assert_eq!(renewed, Some(AccessToken::new("a1")));
    let renewed = within_test_timeout(second.renew(&a0)).await.unwrap();
    assert_eq!(renewed, Some(AccessToken::new("a1")));
}

#[tokio::test]
async fn sources_sharing_a_token_file_refresh_once_in_total() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(token_response("a1", "r1").set_delay(Duration::from_millis(100)))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tokens.json");
    FileTokenStore::new(&file)
        .save(&tokens("a0", Some("r0"), expires_in(3600)))
        .await
        .unwrap();
    let clock = FakeClock::new();
    // Two stores on one path behave like two processes: they share only the file.
    let first = source(&server, FileTokenStore::new(&file), &clock);
    let second = source(&server, FileTokenStore::new(&file), &clock);
    assert_eq!(access(&first).await.unwrap(), "a0");
    assert_eq!(access(&second).await.unwrap(), "a0");
    clock.advance(3600);

    let (a, b) =
        within_test_timeout(async { tokio::join!(first.access_token(), second.access_token()) })
            .await;

    assert_eq!(a.unwrap(), AccessToken::new("a1"));
    assert_eq!(b.unwrap(), AccessToken::new("a1"));
    assert_eq!(
        FileTokenStore::new(&file).load().await.unwrap(),
        Some(tokens("a1", Some("r1"), expires_in(7200)))
    );
}

#[tokio::test]
async fn client_renews_once_after_a_401_and_retries() {
    let server = MockServer::start().await;
    refresh_mock("r0", "a1", "r1")
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path(MEASURE_PATH))
        .and(header("authorization", "Bearer a0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"status": 401, "body": {}, "error": "XRequestID: Not provided invalid_token"}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path(MEASURE_PATH))
        .and(header("authorization", "Bearer a1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"status": 0, "body": {"measuregrps": []}})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let clock = FakeClock::new();
    let store = MemoryTokenStore::with_tokens(tokens("a0", Some("r0"), expires_in(3600)));
    let client = Client::builder()
        .token_source(source(&server, store.clone(), &clock))
        .base_url(&server.uri())
        .build()
        .unwrap();

    let body = within_test_timeout(client.raw().call("measure", "getmeas", &[]))
        .await
        .unwrap();

    assert_eq!(body, json!({"measuregrps": []}));
    assert_eq!(
        store.get(),
        Some(tokens("a1", Some("r1"), expires_in(3600)))
    );
}

#[test]
fn debug_has_no_secrets() {
    let source = RefreshingTokenSource::new(
        App::new(
            "client-id",
            ClientSecret::new("client-secret-value"),
            "https://example.com/cb",
        ),
        MemoryTokenStore::with_tokens(tokens("access-secret", Some("refresh-secret"), None)),
    );
    let debug = format!("{source:?}");
    for secret in ["client-secret-value", "access-secret", "refresh-secret"] {
        assert!(!debug.contains(secret), "{debug}");
    }
}
