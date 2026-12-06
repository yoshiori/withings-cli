//! OAuth token requests against a local mock server, and the file token
//! store against a temporary directory (no network).

mod common;

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};
use withings::oauth::{
    App, FileTokenStore, RefreshToken, RefreshingTokenSource, TokenSet, TokenStore,
};
use withings::{AccessToken, Client, ClientSecret, Error, TokenSource};

use common::{form, header, pairs, within_test_timeout};

const TOKEN_PATH: &str = "/v2/oauth2";
const REDIRECT_URI: &str = "https://example.com/withings/callback";
const EXPIRES_IN: i64 = 10_800;

fn app(server: &MockServer) -> App {
    let uri = server.uri();
    App::new(
        "client-id",
        ClientSecret::new("client-secret"),
        REDIRECT_URI,
    )
    .with_user_agent("oauth-test/1.0")
    .with_endpoints(
        &format!("{uri}/oauth2_user/authorize2"),
        &format!("{uri}{TOKEN_PATH}"),
    )
    .expect("valid test endpoints")
}

/// The answer the spec documents for `requesttoken` (fake values).
fn token_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "status": 0,
        "body": {
            "userid": 363,
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_in": EXPIRES_IN,
            "scope": "user.info,user.metrics",
            "csrf_token": "ignored",
            "token_type": "Bearer"
        }
    }))
}

async fn only_request(server: &MockServer) -> Request {
    let mut requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    requests.pop().unwrap()
}

fn assert_expires_in_three_hours(tokens: &TokenSet, before: Timestamp, after: Timestamp) {
    let lifetime = SignedDuration::from_secs(EXPIRES_IN);
    let expires_at = tokens.expires_at().unwrap();
    assert!(expires_at >= before + lifetime && expires_at <= after + lifetime);
}

#[tokio::test]
async fn exchange_code_posts_the_documented_form() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(token_response())
        .mount(&server)
        .await;

    let before = Timestamp::now();
    let tokens = app(&server).exchange_code("the code").await.unwrap();
    let after = Timestamp::now();

    assert_eq!(tokens.userid(), "363");
    assert_eq!(tokens.access_token(), &AccessToken::new("new-access"));
    assert_eq!(
        tokens.refresh_token(),
        Some(&RefreshToken::new("new-refresh"))
    );
    assert_eq!(tokens.scope(), Some("user.info,user.metrics"));
    assert_expires_in_three_hours(&tokens, before, after);
    let request = only_request(&server).await;
    assert_eq!(
        header(&request, "content-type"),
        "application/x-www-form-urlencoded"
    );
    assert_eq!(header(&request, "user-agent"), "oauth-test/1.0");
    assert!(request.headers.get("authorization").is_none());
    assert_eq!(
        form(&request),
        pairs(&[
            ("action", "requesttoken"),
            ("client_id", "client-id"),
            ("client_secret", "client-secret"),
            ("grant_type", "authorization_code"),
            ("code", "the code"),
            ("redirect_uri", REDIRECT_URI),
        ])
    );
    assert!(request.url.query().is_none());
}

#[tokio::test]
async fn refresh_posts_the_documented_form() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(token_response())
        .mount(&server)
        .await;

    let before = Timestamp::now();
    let tokens = app(&server)
        .refresh(&RefreshToken::new("old-refresh"))
        .await
        .unwrap();
    let after = Timestamp::now();

    assert_eq!(tokens.access_token(), &AccessToken::new("new-access"));
    assert_expires_in_three_hours(&tokens, before, after);
    let request = only_request(&server).await;
    assert_eq!(header(&request, "user-agent"), "oauth-test/1.0");
    assert_eq!(
        form(&request),
        pairs(&[
            ("action", "requesttoken"),
            ("client_id", "client-id"),
            ("client_secret", "client-secret"),
            ("grant_type", "refresh_token"),
            ("refresh_token", "old-refresh"),
        ])
    );
}

#[tokio::test]
async fn default_user_agent_is_sent() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .respond_with(token_response())
        .mount(&server)
        .await;
    let uri = server.uri();
    App::new("id", ClientSecret::new("secret"), REDIRECT_URI)
        .with_endpoints(&uri, &format!("{uri}{TOKEN_PATH}"))
        .unwrap()
        .refresh(&RefreshToken::new("r"))
        .await
        .unwrap();
    assert_eq!(
        header(&only_request(&server).await, "user-agent"),
        concat!("withings/", env!("CARGO_PKG_VERSION"))
    );
}

#[tokio::test]
async fn error_statuses_become_oauth_errors_without_secrets() {
    let server = MockServer::start().await;
    // Withings answers HTTP 200 with the status in the envelope.
    Mock::given(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": 503,
            "body": {},
            "error": "Invalid Params: invalid code"
        })))
        .mount(&server)
        .await;

    let err = app(&server)
        .refresh(&RefreshToken::new("old-refresh"))
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::OAuth { status: 503, message, .. } if message == "Invalid Params: invalid code"),
        "{err:?}"
    );
    assert_eq!(err.status(), Some(503));
    for rendered in [err.to_string(), format!("{err:?}")] {
        assert!(!rendered.contains("old-refresh"), "{rendered}");
        assert!(!rendered.contains("client-secret"), "{rendered}");
    }
}

#[tokio::test]
async fn status_601_from_the_token_endpoint_is_a_rate_limit() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": 601,
            "body": {},
            "error": "Too Many Requests"
        })))
        .mount(&server)
        .await;
    let err = app(&server).exchange_code("c").await.unwrap_err();
    assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
}

#[tokio::test]
async fn http_error_statuses_keep_the_start_of_the_body() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(502).set_body_string("<html>Bad Gateway</html>"))
        .mount(&server)
        .await;

    let err = app(&server)
        .refresh(&RefreshToken::new("r"))
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::HttpStatus { status: 502, body, .. } if body == "<html>Bad Gateway</html>"),
        "{err:?}"
    );
}

#[tokio::test]
async fn malformed_success_bodies_are_decode_errors_without_the_body() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": 0,
            "body": {
                "userid": 1,
                "refresh_token": "leaked-refresh",
                "expires_in": "soon"
            }
        })))
        .mount(&server)
        .await;

    let err = app(&server)
        .refresh(&RefreshToken::new("r"))
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::Decode { path, .. } if path.starts_with("body.")),
        "{err:?}"
    );
    assert!(!format!("{err} {err:?}").contains("leaked-refresh"));
}

#[tokio::test]
async fn transport_errors_do_not_leak_secrets() {
    // Nothing listens on port 9 (discard) of localhost in CI.
    let app = App::new("id", ClientSecret::new("client-secret"), REDIRECT_URI)
        .with_endpoints("http://127.0.0.1:9", "http://127.0.0.1:9/v2/oauth2")
        .unwrap()
        .with_timeout(Duration::from_secs(5));
    let err = app
        .refresh(&RefreshToken::new("old-refresh"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Transport { .. }), "{err:?}");
    let rendered = format!("{err} {err:?}");
    assert!(!rendered.contains("old-refresh"), "{rendered}");
    assert!(!rendered.contains("client-secret"), "{rendered}");
}

// --- FileTokenStore ---

fn tokens(access: &str) -> TokenSet {
    TokenSet::new(
        "12345",
        AccessToken::new(access),
        Some(RefreshToken::new(format!("{access}-refresh"))),
        Some("2026-12-06T00:00:00Z".parse().unwrap()),
    )
    .with_scope("user.metrics")
}

fn file_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn file_store_round_trips_and_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileTokenStore::new(dir.path().join("tokens.json"));

    store.save(&tokens("first")).await.unwrap();
    assert_eq!(store.load().await.unwrap(), Some(tokens("first")));
    store.save(&tokens("second")).await.unwrap();
    assert_eq!(store.load().await.unwrap(), Some(tokens("second")));
}

#[tokio::test]
async fn file_store_reads_a_missing_file_as_nothing_stored() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileTokenStore::new(dir.path().join("absent/tokens.json"));
    assert_eq!(store.load().await.unwrap(), None);
}

#[tokio::test]
async fn file_store_reports_a_corrupt_file_with_its_path_but_not_its_content() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tokens.json");
    std::fs::write(
        &file,
        r#"{"userid": "1", "access_token": 42, "refresh_token": "secret-in-file"}"#,
    )
    .unwrap();

    let err = FileTokenStore::new(&file).load().await.unwrap_err();

    assert!(matches!(err, Error::TokenStore { .. }), "{err:?}");
    let message = err.to_string();
    assert!(message.contains(&file.display().to_string()), "{message}");
    assert!(message.contains("delete it and log in again"), "{message}");
    assert!(!format!("{message} {err:?}").contains("secret-in-file"));
}

#[tokio::test]
async fn file_store_save_is_atomic_and_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tokens.json");
    let store = FileTokenStore::new(&file);

    store.save(&tokens("first")).await.unwrap();
    store.save(&tokens("second")).await.unwrap();

    assert_eq!(file_names(dir.path()), ["tokens.json"]);
    let content: TokenSet = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(content, tokens("second"));
}

#[tokio::test]
async fn file_store_reports_unwritable_locations_with_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, "").unwrap();
    let file = blocker.join("tokens.json");

    let err = FileTokenStore::new(&file)
        .save(&tokens("t"))
        .await
        .unwrap_err();

    assert!(matches!(err, Error::TokenStore { .. }), "{err:?}");
    assert!(
        err.to_string().contains(&file.display().to_string()),
        "{err}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_store_creates_a_private_file_and_private_directories() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("new/nested");
    let file = parent.join("tokens.json");
    let store = FileTokenStore::new(&file);

    store.save(&tokens("t")).await.unwrap();
    drop(store.lock().await.unwrap());

    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&parent), 0o700);
    assert_eq!(mode(&dir.path().join("new")), 0o700);
    assert_eq!(mode(&parent.join("tokens.json.lock")), 0o600);
}

#[cfg(unix)]
#[tokio::test]
async fn file_store_replaces_a_readable_file_with_a_private_one() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tokens.json");
    std::fs::write(&file, "{}").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();

    FileTokenStore::new(&file).save(&tokens("t")).await.unwrap();

    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[tokio::test]
async fn file_store_lock_excludes_other_stores_on_the_same_file() {
    const LOCK_TEST_TIMEOUT: Duration = Duration::from_secs(5);
    const STILL_WAITING: Duration = Duration::from_millis(200);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tokens.json");
    let (first, second) = (FileTokenStore::new(&file), FileTokenStore::new(&file));
    let (acquired_tx, mut acquired_rx) = tokio::sync::mpsc::unbounded_channel();

    let held = tokio::time::timeout(LOCK_TEST_TIMEOUT, first.lock())
        .await
        .expect("an unlocked file was not locked in time")
        .unwrap();
    let waiter = tokio::spawn(async move {
        let lock = second.lock().await.unwrap();
        acquired_tx.send(()).unwrap();
        drop(lock);
    });

    // While the first lock is held, the second store keeps waiting...
    assert!(
        tokio::time::timeout(STILL_WAITING, acquired_rx.recv())
            .await
            .is_err(),
        "the second store entered while the first held the lock"
    );
    // ...and gets in once it is released.
    drop(held);
    tokio::time::timeout(LOCK_TEST_TIMEOUT, acquired_rx.recv())
        .await
        .expect("the lock was not handed over after release")
        .unwrap();
    waiter.await.unwrap();
    assert_eq!(file_names(dir.path()), ["tokens.json.lock"]);
}

// --- the CLI's token file from before this crate ---

/// The exact shape `withings auth` wrote: `Tokens` in the CLI's oauth.rs.
const LEGACY_TOKEN_FILE: &str = r#"{
  "userid": "12345",
  "access_token": "legacy-access",
  "refresh_token": "legacy-refresh",
  "expires_at": 1000
}"#;

#[tokio::test]
async fn a_token_file_written_by_the_old_cli_keeps_working() {
    let server = MockServer::start().await;
    Mock::given(path(TOKEN_PATH))
        .and(wiremock::matchers::body_string_contains(
            "refresh_token=legacy-refresh",
        ))
        .respond_with(token_response())
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/measure"))
        .and(wiremock::matchers::header(
            "authorization",
            "Bearer new-access",
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"status": 0, "body": {"ok": 1}})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tokens.json");
    std::fs::write(&file, LEGACY_TOKEN_FILE).unwrap();

    let loaded = FileTokenStore::new(&file).load().await.unwrap().unwrap();
    assert_eq!(loaded.userid(), "12345");
    assert_eq!(
        loaded.expires_at(),
        Some(Timestamp::from_second(1000).unwrap())
    );

    // The expired access token is refreshed with the stored refresh token,
    // and the file is rewritten in the current shape.
    let source = RefreshingTokenSource::new(app(&server), FileTokenStore::new(&file));
    let client = Client::builder()
        .token_source(source)
        .base_url(&server.uri())
        .build()
        .unwrap();
    let body = within_test_timeout(client.raw().call("measure", "getmeas", &[]))
        .await
        .unwrap();
    assert_eq!(body, json!({"ok": 1}));
    let rewritten: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(rewritten["userid"], "363");
    assert_eq!(rewritten["access_token"], "new-access");
    assert_eq!(rewritten["refresh_token"], "new-refresh");
    assert!(rewritten["expires_at"].as_str().unwrap().ends_with('Z'));
}

#[tokio::test]
async fn a_static_source_never_renews() {
    let source = withings::StaticToken::new("t");
    assert_eq!(source.renew(&AccessToken::new("t")).await.unwrap(), None);
}
