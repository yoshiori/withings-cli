//! Helpers shared by the integration tests.

#![allow(dead_code)]

use std::time::Duration;

use wiremock::Request;

/// Paging and refresh bugs tend to loop or deadlock; fail the test instead
/// of hanging.
pub async fn within_test_timeout<T>(future: impl std::future::Future<Output = T>) -> T {
    const TEST_TIMEOUT: Duration = Duration::from_secs(5);
    tokio::time::timeout(TEST_TIMEOUT, future)
        .await
        .expect("did not finish in time; is it looping?")
}

/// The form fields of a request body, in order.
pub fn form(request: &Request) -> Vec<(String, String)> {
    let body = std::str::from_utf8(&request.body).unwrap();
    reqwest::Url::parse(&format!("http://form/?{body}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

pub fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn header<'a>(request: &'a Request, name: &str) -> &'a str {
    request.headers.get(name).unwrap().to_str().unwrap()
}
