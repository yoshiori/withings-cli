//! Without a TLS feature (`--no-default-features`): building a client works,
//! plain-http base URLs work, and an https request fails with
//! `Error::Transport` before any connection is made. Pins what the crate
//! docs' "Features" section promises.
#![cfg(not(feature = "rustls"))]

use std::error::Error as _;

use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};
use withings::{Client, Error};

#[tokio::test]
async fn https_fails_per_request_without_connecting() {
    // Nothing listens on port 1; a connection attempt would report that
    // instead of the scheme.
    let client = Client::builder()
        .access_token("t")
        .base_url("https://127.0.0.1:1")
        .build()
        .expect("building needs no TLS backend");
    let err = client
        .raw()
        .call("measure", "getmeas", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Transport { .. }), "{err:?}");
    let mut root = err.source().expect("Transport has a source");
    while let Some(cause) = root.source() {
        root = cause;
    }
    assert!(
        root.to_string().contains("scheme is not http"),
        "{root} ({err:?})"
    );
}

#[tokio::test]
async fn plain_http_works() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": 0, "body": {}})),
        )
        .mount(&server)
        .await;
    let client = Client::builder()
        .access_token("t")
        .base_url(&server.uri())
        .build()
        .unwrap();
    assert!(client.raw().call("measure", "getmeas", &[]).await.is_ok());
}
