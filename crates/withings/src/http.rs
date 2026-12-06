//! The request pipeline shared by every call: the form POST, the envelope
//! `{"status": N, "body": ..., "error": "..."}` and the mapping of its status
//! to [`Error`].

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{AccessToken, Client, DecodeReason, Error, Result};

/// The envelope status of a successful call.
pub(crate) const STATUS_OK: i64 = 0;
/// "Authentication failed" for an access token (API reference, "Response
/// Status"); the only status that asks the token source to renew.
pub(crate) const STATUS_INVALID_TOKEN: i64 = 401;
/// "Too many request" (API reference, "Response Status"). Withings allows
/// about one polling request per user every 10 minutes, so waiting inside a
/// request is never worth it: it is returned at once.
pub(crate) const STATUS_RATE_LIMITED: i64 = 601;

/// Error texts are kept only up to this size: enough for any API message,
/// small enough not to bloat errors with a misbehaving proxy's HTML page.
const MAX_ERROR_TEXT_BYTES: usize = 1024;

/// What an envelope said: the decoded `body`, or a non-zero `status`.
#[derive(Debug)]
pub(crate) enum Envelope<T> {
    Success(T),
    Failure { status: i64, message: String },
}

impl Client {
    /// Sends `POST {base_url}/{service}` with `action` and `params` as a form
    /// and decodes the envelope's `body` as `T`.
    ///
    /// Steps: get a token and send it as a bearer token; on envelope status
    /// 401 ask the token source to renew once and retry with a different
    /// token; map 601 and every other failure to [`Error`] without retrying;
    /// decode.
    pub(crate) async fn call_json<T: DeserializeOwned>(
        &self,
        service: &str,
        action: &str,
        params: &[(String, String)],
    ) -> Result<T> {
        let inner = &self.inner;
        let url = format!("{}/{}", inner.base_url, service);
        let mut form: Vec<(&str, &str)> = Vec::with_capacity(params.len() + 1);
        form.push(("action", action));
        form.extend(params.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let mut token = inner.tokens.access_token().await?;
        let mut renewed = false;
        loop {
            match post_envelope(&inner.http, &url, Some(&token), &form).await? {
                Envelope::Success(body) => return Ok(body),
                Envelope::Failure {
                    status: STATUS_INVALID_TOKEN,
                    message,
                } => {
                    if !renewed {
                        renewed = true;
                        match inner.tokens.renew(&token).await? {
                            Some(new_token) if new_token != token => {
                                token = new_token;
                                continue;
                            }
                            _ => {}
                        }
                    }
                    return Err(Error::Unauthorized { message });
                }
                Envelope::Failure {
                    status: STATUS_RATE_LIMITED,
                    message,
                } => return Err(Error::RateLimited { message }),
                Envelope::Failure { status, message } => {
                    return Err(Error::Api { status, message });
                }
            }
        }
    }
}

/// Posts `form` to `url` and reads the envelope: transport failures and
/// non-success HTTP statuses become errors, the rest is decoded.
pub(crate) async fn post_envelope<T: DeserializeOwned>(
    http: &reqwest::Client,
    url: &str,
    bearer: Option<&AccessToken>,
    form: &[(&str, &str)],
) -> Result<Envelope<T>> {
    let mut request = http.post(url).form(form);
    if let Some(token) = bearer {
        request = request.bearer_auth(token.expose_secret());
    }
    let response = request.send().await.map_err(Error::transport)?;
    let status = response.status();
    let body = response.bytes().await.map_err(Error::transport)?;
    if !status.is_success() {
        return Err(Error::HttpStatus {
            status: status.as_u16(),
            body: truncated(&String::from_utf8_lossy(&body)),
        });
    }
    decode_envelope(&body)
}

#[derive(Deserialize)]
struct RawEnvelope {
    status: i64,
    #[serde(default)]
    body: Value,
    #[serde(default)]
    error: Option<Value>,
}

/// Reads an envelope. `body` is decoded as `T` only when `status` is 0:
/// failed calls carry an empty or partial body.
pub(crate) fn decode_envelope<T: DeserializeOwned>(bytes: &[u8]) -> Result<Envelope<T>> {
    let envelope: RawEnvelope = decode(bytes)?;
    if envelope.status != STATUS_OK {
        let message = match envelope.error {
            Some(Value::String(message)) => message,
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        return Ok(Envelope::Failure {
            status: envelope.status,
            message: truncated(&message),
        });
    }
    decode_value(envelope.body, "body").map(Envelope::Success)
}

/// Decodes JSON, reporting where in the document it failed but never the
/// document itself (it is health data).
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|e| decode_error(e.path().to_string(), e.inner(), None))?;
    deserializer
        .end()
        .map_err(|e| decode_error(".".to_owned(), &e, None))?;
    Ok(value)
}

/// Decodes a part of a document that was already parsed; `prefix` is its
/// path in the document, so that errors name the full path.
pub(crate) fn decode_value<T: DeserializeOwned>(value: Value, prefix: &str) -> Result<T> {
    serde_path_to_error::deserialize(value)
        .map_err(|e| decode_error(e.path().to_string(), e.inner(), Some(prefix)))
}

/// Builds [`Error::Decode`] without keeping serde's message, which quotes
/// the value that failed (see [`DecodeReason`]).
fn decode_error(path: String, error: &serde_json::Error, prefix: Option<&str>) -> Error {
    let (reason, missing_field) = DecodeReason::classify(error);
    let path = match missing_field {
        Some(field) if path == "." => field,
        Some(field) => format!("{path}.{field}"),
        None => path,
    };
    let path = match prefix {
        None => path,
        Some(prefix) if path == "." => prefix.to_owned(),
        Some(prefix) if path.starts_with('[') => format!("{prefix}{path}"),
        Some(prefix) => format!("{prefix}.{path}"),
    };
    Error::Decode { path, reason }
}

/// The start of `text`, at most [`MAX_ERROR_TEXT_BYTES`], cut on a character
/// boundary.
pub(crate) fn truncated(text: &str) -> String {
    if text.len() <= MAX_ERROR_TEXT_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_ERROR_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::JsonKind;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Model {
        count: i64,
        #[serde(default)]
        items: Vec<Item>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Item {
        date: i64,
    }

    fn envelope(json: &str) -> Result<Envelope<Model>> {
        decode_envelope(json.as_bytes())
    }

    #[test]
    fn a_zero_status_decodes_the_body() {
        let Envelope::Success(model) = envelope(r#"{"status":0,"body":{"count":3}}"#).unwrap()
        else {
            panic!("not a success");
        };
        assert_eq!(
            model,
            Model {
                count: 3,
                items: vec![]
            }
        );
    }

    #[test]
    fn a_non_zero_status_keeps_status_and_message_and_ignores_the_body() {
        // The body of a failed call does not match the model; it must not be
        // decoded.
        let failure = envelope(r#"{"status":503,"body":{},"error":"Invalid Params"}"#).unwrap();
        assert!(
            matches!(&failure, Envelope::Failure { status: 503, message } if message == "Invalid Params"),
            "{failure:?}"
        );
        let failure = envelope(r#"{"status":2554}"#).unwrap();
        assert!(
            matches!(&failure, Envelope::Failure { status: 2554, message } if message.is_empty()),
            "{failure:?}"
        );
    }

    #[test]
    fn long_messages_are_truncated_on_a_char_boundary() {
        let long = "é".repeat(MAX_ERROR_TEXT_BYTES);
        let json = serde_json::json!({"status": 503, "error": long}).to_string();
        let Envelope::Failure { message, .. } = envelope(&json).unwrap() else {
            panic!("not a failure");
        };
        assert!(message.len() <= MAX_ERROR_TEXT_BYTES + '…'.len_utf8());
        assert!(message.ends_with('…'));
    }

    #[test]
    fn decode_errors_name_the_full_path_in_the_envelope() {
        let cases = [
            (
                r#"{"status":0,"body":{"count":"x"}}"#,
                "body.count",
                DecodeReason::InvalidType {
                    expected: JsonKind::Integer,
                    found: JsonKind::String,
                },
            ),
            (
                r#"{"status":0,"body":{"count":1,"items":[{"date":1},{"date":"x"}]}}"#,
                "body.items[1].date",
                DecodeReason::InvalidType {
                    expected: JsonKind::Integer,
                    found: JsonKind::String,
                },
            ),
            (
                r#"{"status":0,"body":{}}"#,
                "body.count",
                DecodeReason::MissingField,
            ),
            (
                r#"{"status":0}"#,
                "body",
                DecodeReason::InvalidType {
                    expected: JsonKind::Object,
                    found: JsonKind::Null,
                },
            ),
            (
                r#"{"status":"0"}"#,
                "status",
                DecodeReason::InvalidType {
                    expected: JsonKind::Integer,
                    found: JsonKind::String,
                },
            ),
            (r#"{"body":{}}"#, "status", DecodeReason::MissingField),
            ("<html>", ".", DecodeReason::Syntax { line: 1, column: 1 }),
            (r#"{"status":0,"body":{"#, "body.?", DecodeReason::Truncated),
        ];
        for (json, expected_path, expected_reason) in cases {
            let err = envelope(json).unwrap_err();
            let Error::Decode { path, reason } = &err else {
                panic!("{json}: {err:?}");
            };
            assert_eq!(
                (path.as_str(), *reason),
                (expected_path, expected_reason),
                "{json}"
            );
        }
    }

    #[test]
    fn short_text_is_kept_whole() {
        assert_eq!(truncated("Bad Gateway"), "Bad Gateway");
    }

    /// A typed model like the ones M2 adds: the canary test needs a type
    /// that can fail on a value, and typed calls are crate-internal so far.
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Group {
        grpid: i64,
        date: jiff::Timestamp,
        day: Option<jiff::civil::Date>,
        model: String,
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct GroupList {
        series: Vec<Group>,
    }

    /// Every message `error` can produce: `Display`, both `Debug` forms, and
    /// each message along the `source()` chain.
    fn everything_printed(error: &Error) -> Vec<String> {
        let mut printed = vec![
            error.to_string(),
            format!("{error:?}"),
            format!("{error:#?}"),
        ];
        let mut next = std::error::Error::source(error);
        while let Some(cause) = next {
            printed.push(cause.to_string());
            printed.push(format!("{cause:?}"));
            next = cause.source();
        }
        printed
    }

    #[tokio::test]
    async fn decode_errors_never_show_the_value_that_failed() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const CANARY_STRING: &str = "CANARY-7f3a";
        const CANARY_INTEGER: &str = "424242";
        const CANARY_FLOAT: &str = "4242.75";
        const CANARY_DATE: &str = "1999-13-42";
        const CANARY_TIMESTAMP: &str = "2026-11-01T99:42:00Z";
        let mismatch = |expected, found| DecodeReason::InvalidType { expected, found };
        let group = || {
            serde_json::json!({
                "grpid": 1, "date": "2026-11-01T00:00:00Z", "day": "2026-11-01", "model": "Body+"
            })
        };
        let with_field = |field: &str, value: Value| {
            let mut doc = group();
            doc[field] = value;
            doc
        };
        let mut missing_date = with_field("model", serde_json::json!(CANARY_STRING));
        missing_date.as_object_mut().unwrap().remove("date");
        let page = |doc: Value| {
            serde_json::json!({ "status": 0, "body": { "series": [doc] } }).to_string()
        };
        let cases: Vec<(String, &str, DecodeReason, &str)> = vec![
            (
                page(with_field("grpid", serde_json::json!(CANARY_STRING))),
                CANARY_STRING,
                mismatch(JsonKind::Integer, JsonKind::String),
                "body.series[0].grpid",
            ),
            (
                page(with_field("model", serde_json::json!(424_242))),
                CANARY_INTEGER,
                mismatch(JsonKind::String, JsonKind::Integer),
                "body.series[0].model",
            ),
            (
                page(with_field("grpid", serde_json::json!(4242.75))),
                CANARY_FLOAT,
                mismatch(JsonKind::Integer, JsonKind::Number),
                "body.series[0].grpid",
            ),
            (
                page(with_field("day", serde_json::json!(CANARY_DATE))),
                CANARY_DATE,
                DecodeReason::Unparseable,
                "body.series[0].day",
            ),
            (
                page(with_field("date", serde_json::json!(CANARY_TIMESTAMP))),
                CANARY_TIMESTAMP,
                DecodeReason::Unparseable,
                "body.series[0].date",
            ),
            (
                page(missing_date),
                CANARY_STRING,
                DecodeReason::MissingField,
                "body.series[0].date",
            ),
            (
                format!(r#"{{"status": 0, "body": {{"series": [{{"model": "{CANARY_STRING}"#),
                CANARY_STRING,
                DecodeReason::Truncated,
                "body.series[0].model",
            ),
        ];

        for (json, canary, reason, expected_path) in cases {
            let server = MockServer::start().await;
            Mock::given(path("/measure"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_raw(json.clone(), "application/json"),
                )
                .mount(&server)
                .await;
            let client = Client::builder()
                .access_token("t")
                .base_url(&server.uri())
                .build()
                .unwrap();
            let err = client
                .call_json::<GroupList>("measure", "getmeas", &[])
                .await
                .unwrap_err();

            for printed in everything_printed(&err) {
                assert!(!printed.contains(canary), "{json} leaked into: {printed}");
            }
            let Error::Decode { path, reason: got } = &err else {
                panic!("{json}: {err:?}");
            };
            assert_eq!((path.as_str(), *got), (expected_path, reason), "{json}");
            assert!(err.to_string().contains(&got.to_string()), "{err}");
        }
    }
}
