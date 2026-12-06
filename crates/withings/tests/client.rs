//! Request pipeline tests against a local mock server (no network).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};
use withings::{AccessToken, Client, Error, TokenSource};

use common::{form, header, pairs, within_test_timeout};

const MEASURE_PATH: &str = "/measure";
const SLEEP_PATH: &str = "/v2/sleep";

fn client(server: &MockServer) -> Client {
    Client::builder()
        .access_token("test-token")
        .base_url(&server.uri())
        .build()
        .unwrap()
}

fn envelope(status: i64, body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "status": status, "body": body }))
}

fn failure(status: i64, error: &str) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({ "status": status, "body": {}, "error": error }))
}

async fn requests(server: &MockServer) -> Vec<Request> {
    server.received_requests().await.unwrap()
}

// --- the request ---

#[tokio::test]
async fn call_posts_a_form_with_the_action_and_a_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(MEASURE_PATH))
        .respond_with(envelope(
            0,
            json!({"measuregrps": [], "timezone": "Asia/Tokyo"}),
        ))
        .mount(&server)
        .await;

    let body = client(&server)
        .raw()
        .call(
            "measure",
            "getmeas",
            &[("category", "1"), ("meastypes", "1,6")],
        )
        .await
        .unwrap();

    assert_eq!(body, json!({"measuregrps": [], "timezone": "Asia/Tokyo"}));
    let requests = requests(&server).await;
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(header(request, "authorization"), "Bearer test-token");
    assert_eq!(
        header(request, "content-type"),
        "application/x-www-form-urlencoded"
    );
    assert_eq!(
        header(request, "user-agent"),
        concat!("withings/", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        form(request),
        pairs(&[
            ("action", "getmeas"),
            ("category", "1"),
            ("meastypes", "1,6")
        ])
    );
    assert!(request.url.query().is_none());
}

#[tokio::test]
async fn user_agent_and_base_url_path_are_honoured() {
    let server = MockServer::start().await;
    Mock::given(path(format!("/proxy{SLEEP_PATH}")))
        .respond_with(envelope(0, json!({})))
        .mount(&server)
        .await;
    let client = Client::builder()
        .access_token("t")
        .base_url(&format!("{}/proxy/", server.uri()))
        .user_agent("my-app/1.0")
        .build()
        .unwrap();

    client.raw().call("v2/sleep", "get", &[]).await.unwrap();

    assert_eq!(
        header(&requests(&server).await[0], "user-agent"),
        "my-app/1.0"
    );
}

#[tokio::test]
async fn a_missing_body_is_null() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": 0})))
        .mount(&server)
        .await;
    let body = client(&server)
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap();
    assert_eq!(body, Value::Null);
}

#[tokio::test]
async fn raw_rejects_bad_arguments_without_a_request() {
    let server = MockServer::start().await;
    let raw = client(&server).raw();
    for (service, action, params) in [
        ("../measure", "getmeas", vec![]),
        ("/measure", "getmeas", vec![]),
        ("measure?x=1", "getmeas", vec![]),
        ("measure", "", vec![]),
        ("measure", "get meas", vec![]),
        ("measure", "getmeas", vec![("action", "other")]),
    ] {
        let err = raw.call(service, action, &params).await.unwrap_err();
        assert!(
            matches!(err, Error::InvalidArgument { .. }),
            "{service} {action}: {err:?}"
        );
    }
    let err = raw
        .list("v2/sleep", "getsummary", &[("offset", "1")], "series")
        .all()
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
    let err = raw
        .list("v2//sleep", "getsummary", &[], "series")
        .all()
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
    let err = raw
        .list("v2/sleep", "getsummary", &[], "")
        .all()
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
    assert!(requests(&server).await.is_empty());
}

// --- status 401 and token renewal ---

#[tokio::test]
async fn status_401_with_a_static_token_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(failure(401, "XRequestID: Not provided invalid_token"))
        .mount(&server)
        .await;

    let err = client(&server)
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::Unauthorized { message, .. } if message == "XRequestID: Not provided invalid_token"),
        "{err:?}"
    );
    assert_eq!(err.status(), Some(401));
    assert_eq!(requests(&server).await.len(), 1);
}

/// Returns `old`, then hands out `new` when asked to renew.
struct RenewingSource {
    renewals: Arc<AtomicUsize>,
}

impl TokenSource for RenewingSource {
    async fn access_token(&self) -> withings::Result<AccessToken> {
        Ok(AccessToken::new("old"))
    }

    async fn renew(&self, rejected: &AccessToken) -> withings::Result<Option<AccessToken>> {
        assert_eq!(rejected.expose_secret(), "old");
        self.renewals.fetch_add(1, Ordering::SeqCst);
        Ok(Some(AccessToken::new("new")))
    }
}

fn renewing_client(server: &MockServer) -> (Client, Arc<AtomicUsize>) {
    let renewals = Arc::new(AtomicUsize::new(0));
    let client = Client::builder()
        .token_source(RenewingSource {
            renewals: renewals.clone(),
        })
        .base_url(&server.uri())
        .build()
        .unwrap();
    (client, renewals)
}

#[tokio::test]
async fn status_401_retries_once_with_a_renewed_token() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .and(wiremock::matchers::header("authorization", "Bearer old"))
        .respond_with(failure(401, "invalid_token"))
        .mount(&server)
        .await;
    Mock::given(path(MEASURE_PATH))
        .and(wiremock::matchers::header("authorization", "Bearer new"))
        .respond_with(envelope(0, json!({"ok": true})))
        .mount(&server)
        .await;
    let (client, renewals) = renewing_client(&server);

    let body = client
        .raw()
        .call("measure", "getmeas", &[("category", "1")])
        .await
        .unwrap();

    assert_eq!(body, json!({"ok": true}));
    assert_eq!(renewals.load(Ordering::SeqCst), 1);
    let requests = requests(&server).await;
    assert_eq!(requests.len(), 2);
    assert_eq!(header(&requests[0], "authorization"), "Bearer old");
    assert_eq!(header(&requests[1], "authorization"), "Bearer new");
    // The retry repeats the whole form.
    assert_eq!(form(&requests[0]), form(&requests[1]));
}

#[tokio::test]
async fn status_401_twice_gives_up_without_a_third_request() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(failure(401, "invalid_token"))
        .mount(&server)
        .await;
    let (client, renewals) = renewing_client(&server);

    let err = client
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Unauthorized { .. }), "{err:?}");
    assert_eq!(renewals.load(Ordering::SeqCst), 1);
    assert_eq!(requests(&server).await.len(), 2);
}

/// Hands back the rejected token itself, which must not be retried.
struct SameTokenSource;

impl TokenSource for SameTokenSource {
    async fn access_token(&self) -> withings::Result<AccessToken> {
        Ok(AccessToken::new("same"))
    }

    async fn renew(&self, rejected: &AccessToken) -> withings::Result<Option<AccessToken>> {
        Ok(Some(rejected.clone()))
    }
}

#[tokio::test]
async fn renewing_to_the_rejected_token_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(failure(401, "invalid_token"))
        .mount(&server)
        .await;
    let client = Client::builder()
        .token_source(SameTokenSource)
        .base_url(&server.uri())
        .build()
        .unwrap();

    let err = client
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Unauthorized { .. }), "{err:?}");
    assert_eq!(requests(&server).await.len(), 1);
}

struct FailingSource;

impl TokenSource for FailingSource {
    async fn access_token(&self) -> withings::Result<AccessToken> {
        Err(Error::token_source("token file is unreadable"))
    }
}

#[tokio::test]
async fn token_source_failures_are_reported_without_a_request() {
    let server = MockServer::start().await;
    let client = Client::builder()
        .token_source(FailingSource)
        .base_url(&server.uri())
        .build()
        .unwrap();
    let err = client
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, Error::TokenSource { .. }), "{err:?}");
    assert!(err.to_string().contains("token file is unreadable"));
    assert!(requests(&server).await.is_empty());
}

// --- status mapping ---

#[tokio::test]
async fn status_601_is_returned_at_once_without_retry_or_renewal() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(failure(601, "Too Many Requests"))
        .mount(&server)
        .await;
    let (client, renewals) = renewing_client(&server);

    // Withings' limit is about 10 minutes, so any wait would show here,
    // whether it yields to the runtime or blocks the thread.
    const NO_WAIT: Duration = Duration::from_secs(2);
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(NO_WAIT, client.raw().call("measure", "getmeas", &[]))
        .await
        .expect("a rate limit must not be waited out")
        .unwrap_err();
    assert!(
        started.elapsed() < NO_WAIT,
        "waited {:?}",
        started.elapsed()
    );

    assert!(
        matches!(&err, Error::RateLimited { message, .. } if message == "Too Many Requests"),
        "{err:?}"
    );
    assert_eq!(err.status(), Some(601));
    assert!(err.to_string().contains("10 minutes"), "{err}");
    assert_eq!(renewals.load(Ordering::SeqCst), 0);
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn other_statuses_become_api_errors() {
    let server = MockServer::start().await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(failure(503, "Invalid Params: startdateymd is required"))
        .mount(&server)
        .await;

    let err = client(&server)
        .raw()
        .call("v2/sleep", "getsummary", &[])
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::Api { status: 503, message, .. } if message == "Invalid Params: startdateymd is required"),
        "{err:?}"
    );
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn http_errors_keep_the_start_of_the_body() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(ResponseTemplate::new(502).set_body_string("<html>Bad Gateway</html>"))
        .mount(&server)
        .await;

    let err = client(&server)
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();

    assert!(
        matches!(&err, Error::HttpStatus { status: 502, body, .. } if body == "<html>Bad Gateway</html>"),
        "{err:?}"
    );
    assert_eq!(err.status(), None);
}

#[tokio::test]
async fn a_body_that_is_not_an_envelope_is_a_decode_error() {
    let server = MockServer::start().await;
    Mock::given(path(MEASURE_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>maintenance</html>"))
        .mount(&server)
        .await;
    let err = client(&server)
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::Decode { path, reason: withings::DecodeReason::Syntax { .. }, .. } if path == "."),
        "{err:?}"
    );
}

#[tokio::test]
async fn transport_errors_do_not_leak_the_token() {
    // Nothing listens on port 9 (discard) of localhost in CI.
    let client = Client::builder()
        .access_token("secret-access-token")
        .base_url("http://127.0.0.1:9")
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let err = client
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Transport { .. }), "{err:?}");
    assert!(!format!("{err} {err:?}").contains("secret-access-token"));
}

// --- paging ---

fn series_page(items: &[i64], more: Value, offset: Option<i64>) -> ResponseTemplate {
    let series: Vec<Value> = items.iter().map(|i| json!({ "id": i })).collect();
    let mut body = json!({ "series": series, "more": more });
    if let Some(offset) = offset {
        body["offset"] = json!(offset);
    }
    envelope(0, body)
}

fn offset_of(request: &Request) -> Option<String> {
    form(request)
        .into_iter()
        .find(|(k, _)| k == "offset")
        .map(|(_, v)| v)
}

fn ids(items: &[Value]) -> Vec<i64> {
    items.iter().map(|v| v["id"].as_i64().unwrap()).collect()
}

/// Answers the first page and the page at `offset` 2 (sent as a form field).
async fn two_pages(server: &MockServer, more: Value) {
    Mock::given(path(SLEEP_PATH))
        .and(body_string_contains("offset=2"))
        .respond_with(series_page(&[3], json!(false), Some(0)))
        .mount(server)
        .await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(series_page(&[1, 2], more, Some(2)))
        .mount(server)
        .await;
}

#[tokio::test]
async fn pages_follow_more_and_offset() {
    for more in [json!(true), json!(1)] {
        let server = MockServer::start().await;
        two_pages(&server, more.clone()).await;

        let items = within_test_timeout(
            client(&server)
                .raw()
                .list(
                    "v2/sleep",
                    "getsummary",
                    &[("startdateymd", "2026-11-01")],
                    "series",
                )
                .all(),
        )
        .await
        .unwrap();

        assert_eq!(ids(&items), [1, 2, 3], "more = {more}");
        let requests = requests(&server).await;
        assert_eq!(requests.len(), 2);
        assert_eq!(
            form(&requests[0]),
            pairs(&[("action", "getsummary"), ("startdateymd", "2026-11-01")])
        );
        assert_eq!(
            form(&requests[1]),
            pairs(&[
                ("action", "getsummary"),
                ("startdateymd", "2026-11-01"),
                ("offset", "2")
            ])
        );
    }
}

#[tokio::test]
async fn next_page_returns_items_buffered_by_next_first() {
    let server = MockServer::start().await;
    two_pages(&server, json!(1)).await;
    let mut pages = client(&server)
        .raw()
        .list("v2/sleep", "getsummary", &[], "series");

    assert_eq!(pages.next().await.unwrap().unwrap()["id"], 1);
    let buffered = pages.next_page().await.unwrap().unwrap();
    assert_eq!(ids(buffered.items()), [2]);
    assert_eq!(buffered.next_offset(), Some(2));
    assert_eq!(requests(&server).await.len(), 1);

    let last = pages.next_page().await.unwrap().unwrap();
    assert_eq!(last.next_offset(), None);
    assert_eq!(ids(&last.into_items()), [3]);
    assert!(pages.next().await.unwrap().is_none());
    assert!(pages.next_page().await.unwrap().is_none());
    assert_eq!(requests(&server).await.len(), 2);
}

#[tokio::test]
async fn next_page_dropped_mid_request_loses_and_repeats_nothing() {
    const ABANDON_AFTER: Duration = Duration::from_millis(200);
    const TOO_LATE: Duration = Duration::from_secs(30);
    let server = MockServer::start().await;
    // Mocks match in mount order: each page's first request gets the slow
    // answer (once), every later request the prompt one.
    for (second, page) in [
        (true, series_page(&[3], json!(false), Some(0))),
        (false, series_page(&[1, 2], json!(1), Some(2))),
    ] {
        for slow in [true, false] {
            let mock = if second {
                Mock::given(path(SLEEP_PATH)).and(body_string_contains("offset=2"))
            } else {
                Mock::given(path(SLEEP_PATH))
            };
            if slow {
                mock.respond_with(page.clone().set_delay(TOO_LATE))
                    .up_to_n_times(1)
                    .mount(&server)
                    .await;
            } else {
                mock.respond_with(page.clone()).mount(&server).await;
            }
        }
    }
    let mut pages = client(&server)
        .raw()
        .list("v2/sleep", "getsummary", &[], "series");

    let items = within_test_timeout(async {
        let mut items = Vec::new();
        for _ in 0..2 {
            let abandoned = tokio::time::timeout(ABANDON_AFTER, pages.next_page()).await;
            assert!(abandoned.is_err(), "the slow answer arrived in time");
            items.extend(pages.next_page().await.unwrap().unwrap().into_items());
        }
        assert!(pages.next_page().await.unwrap().is_none());
        items
    })
    .await;

    assert_eq!(ids(&items), [1, 2, 3]);
    let offsets: Vec<Option<String>> = requests(&server).await.iter().map(offset_of).collect();
    let two = Some("2".to_owned());
    assert_eq!(offsets, [None, None, two.clone(), two]);
}

#[tokio::test]
async fn a_missing_or_null_list_is_empty() {
    for body in [json!({"more": false}), json!({"series": null, "more": 0})] {
        let server = MockServer::start().await;
        Mock::given(path(SLEEP_PATH))
            .respond_with(envelope(0, body.clone()))
            .mount(&server)
            .await;
        let items = client(&server)
            .raw()
            .list("v2/sleep", "getsummary", &[], "series")
            .all()
            .await
            .unwrap();
        assert!(items.is_empty(), "{body}");
    }
}

#[tokio::test]
async fn a_list_that_is_not_an_array_is_a_decode_error() {
    let server = MockServer::start().await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(envelope(0, json!({"series": {"a": 1}, "more": false})))
        .mount(&server)
        .await;
    let err = client(&server)
        .raw()
        .list("v2/sleep", "getsummary", &[], "series")
        .all()
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::Decode { path, .. } if path == "body.series"),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_repeated_offset_stops_paging() {
    let server = MockServer::start().await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(series_page(&[1], json!(true), Some(5)))
        .mount(&server)
        .await;
    let mut pages = client(&server)
        .raw()
        .list("v2/sleep", "getsummary", &[], "series");

    let err = within_test_timeout(async {
        while pages.next_page().await?.is_some() {}
        Ok(())
    })
    .await
    .unwrap_err();

    assert!(matches!(err, Error::InvalidResponse { .. }), "{err:?}");
    assert!(err.to_string().contains("endless loop"), "{err}");
    // The pager is finished and does not request the same page again.
    assert!(pages.next_page().await.unwrap().is_none());
    assert_eq!(requests(&server).await.len(), 2);
}

#[tokio::test]
async fn more_without_an_offset_stops_paging() {
    let server = MockServer::start().await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(series_page(&[1], json!(1), None))
        .mount(&server)
        .await;
    let err = within_test_timeout(
        client(&server)
            .raw()
            .list("v2/sleep", "getsummary", &[], "series")
            .all(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::InvalidResponse { .. }), "{err:?}");
    assert_eq!(requests(&server).await.len(), 1);
}

/// Always announces another page, at a new offset each time.
struct EndlessPages(AtomicI64);

impl Respond for EndlessPages {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let offset = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        series_page(&[offset], json!(1), Some(offset))
    }
}

#[tokio::test]
async fn paging_stops_after_one_hundred_pages() {
    let server = MockServer::start().await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(EndlessPages(AtomicI64::new(0)))
        .mount(&server)
        .await;
    let mut pages = client(&server)
        .raw()
        .list("v2/sleep", "getsummary", &[], "series");

    let (fetched, err) = within_test_timeout(async {
        let mut fetched = 0;
        loop {
            match pages.next_page().await {
                Ok(Some(_)) => fetched += 1,
                Ok(None) => panic!("the endless list ended"),
                Err(err) => return (fetched, err),
            }
        }
    })
    .await;

    assert_eq!(fetched, 100);
    assert!(matches!(err, Error::InvalidResponse { .. }), "{err:?}");
    assert!(err.to_string().contains("100 pages"), "{err}");
    assert!(pages.next_page().await.unwrap().is_none());
    assert_eq!(requests(&server).await.len(), 100);
}

#[tokio::test]
async fn paging_errors_are_retried_by_the_next_call() {
    let server = MockServer::start().await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(failure(601, "Too Many Requests"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path(SLEEP_PATH))
        .respond_with(series_page(&[1], json!(false), None))
        .mount(&server)
        .await;
    let mut pages = client(&server)
        .raw()
        .list("v2/sleep", "getsummary", &[], "series");

    let err = pages.next_page().await.unwrap_err();
    assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
    let page = pages.next_page().await.unwrap().unwrap();
    assert_eq!(ids(page.items()), [1]);
    assert_eq!(offset_of(&requests(&server).await[1]), None);
}
