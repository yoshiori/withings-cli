//! Typed async client for the [Withings API](https://developer.withings.com/api-reference/).
//!
//! This is an unofficial project and is not affiliated with Withings.
//!
//! **Status:** the core is in place (client, request pipeline, errors,
//! paging, OAuth login and token refresh); typed endpoints and response
//! models are not yet. Until they arrive, call any service through
//! [`Client::raw`], which returns the response body as
//! [`serde_json::Value`].
//!
//! # Example
//!
//! Read the weight measurements of the last week with an OAuth2 access
//! token:
//!
//! ```no_run
//! # async fn run() -> withings::Result<()> {
//! let client = withings::Client::builder()
//!     .access_token("my-oauth-access-token")
//!     .user_agent("my-app/1.0")
//!     .build()?;
//! let since = (withings::jiff::Timestamp::now() - withings::jiff::SignedDuration::from_hours(7 * 24))
//!     .as_second()
//!     .to_string();
//! // `measure getmeas` pages with `more` / `offset`; its list is `measuregrps`.
//! let mut groups = client.raw().list(
//!     "measure",
//!     "getmeas",
//!     &[("meastypes", "1"), ("category", "1"), ("startdate", &since)],
//!     "measuregrps",
//! );
//! while let Some(group) = groups.next().await? {
//!     println!("{group}");
//! }
//! # Ok(()) }
//! ```
//!
//! For a login that lasts, run the OAuth2 flow once and let a
//! [`oauth::RefreshingTokenSource`] keep the tokens fresh; see [`oauth`].
//!
//! # Overview
//!
//! - [`Client`] issues requests. Every Withings call is a form `POST` of an
//!   `action` and its parameters to a service such as `measure` or
//!   `v2/sleep`; [`Raw`] sends any of them and returns the body as JSON.
//! - Lists are [`Pages`]: fetched lazily, following Withings' `more` /
//!   `offset`, and stopped with an error if paging does not end.
//! - Every failure is an [`Error`] whose message says what to do. Withings
//!   puts errors in a `status` inside an HTTP 200 answer; status 401 gives
//!   the [`TokenSource`] one chance to renew the token, and status 601 (rate
//!   limited, about one polling request per user every 10 minutes) is
//!   returned at once, never retried.
//! - Decoding errors name the JSON path and a [`DecodeReason`], never the
//!   value that failed: responses are health data.
//! - [`oauth`] runs the OAuth2 login, stores the tokens and refreshes them
//!   ([`oauth::RefreshingTokenSource`]), saving each rotated refresh token
//!   before it is used.
//!
//! # Requirements
//!
//! This crate requires a Tokio 1.x runtime with IO and time enabled
//! (`#[tokio::main]`, or a runtime built with `enable_all`). Polling a request
//! future outside such a runtime panics: with no runtime ("there is no reactor
//! running"), or with a runtime that lacks the IO or the time driver. OAuth
//! requests, [`oauth::FileTokenStore`] and [`oauth::RefreshingTokenSource`]
//! also panic outside a Tokio runtime; see their `# Panics` sections.
//! Building a [`Client`] needs no runtime.
//!
//! # Features
//!
//! - `rustls` (default): HTTPS through rustls, with the aws-lc-rs crypto
//!   provider and the platform's certificate verifier.
//!
//! The crate also builds with no TLS feature (`default-features = false`),
//! so that other TLS backends can be added as features later without
//! breaking such builds. Without one, clients and [`oauth::App`] still
//! build, and plain-`http` URLs (a local proxy, a mock server in tests)
//! work. Every request to an `https` URL, which includes all of Withings'
//! endpoints, fails with [`Error::Transport`] before any connection is
//! made; its source chain ends in reqwest's "invalid URL, scheme is not
//! http".

mod auth;
mod client;
mod decode_reason;
mod endpoints;
mod error;
mod http;
pub mod models;
pub mod oauth;
mod offset_datetime;
mod pages;
mod range;
mod raw;
#[cfg(test)]
mod spec_conformance;
mod unknown;

pub use auth::{AccessToken, ClientSecret, StaticToken, TokenSource};
pub use client::{Client, ClientBuilder};
pub use decode_reason::{DecodeReason, JsonKind};
pub use endpoints::{DailyRequest, Day, DayByDayRequest, MeasureRequest, PerDay};
pub use error::{Error, ReauthReason, Result};
pub use offset_datetime::OffsetDateTime;
pub use pages::{Page, Pages};
pub use range::{DEFAULT_SPAN_DAYS, DayRange, DayWindow, SLEEP_DAY_START};
pub use raw::Raw;
pub use unknown::{UnknownId, UnknownValue};

/// The `jiff` crate, re-exported because its types appear in this crate's
/// API ([`oauth::TokenSet::expires_at`]).
pub use jiff;

// Compiles the README's code blocks as doctests, so the crates.io page cannot
// drift from the API.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

#[cfg(test)]
mod send_sync {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}
    fn assert_send_sync<T: Send + Sync + 'static>() {}

    #[test]
    fn public_handles_are_send_and_sync() {
        assert_send_sync::<Client>();
        assert_send_sync::<Raw>();
        assert_send_sync::<Pages<serde_json::Value>>();
        assert_send_sync::<Error>();
        assert_send_sync::<PerDay<models::SleepSegment>>();
        assert_send_sync::<MeasureRequest>();
        assert_send_sync::<DailyRequest<models::Activity>>();
        assert_send_sync::<DayByDayRequest<models::IntradayEntry>>();
        assert_send_sync::<models::MeasureGroup>();
        assert_send_sync::<models::IntradayEntry>();
    }

    #[test]
    fn request_futures_are_send() {
        // Only constructed, never polled: this checks the types, not the network.
        let client = Client::builder().access_token("t").build().unwrap();
        let raw = client.raw();
        assert_send(&raw.call("measure", "getmeas", &[]));
        let mut pages = raw.list("measure", "getmeas", &[], "measuregrps");
        assert_send(&pages.next_page());
        assert_send(&pages.next());
        assert_send(&raw.list("measure", "getmeas", &[], "measuregrps").all());
        let tz = jiff::tz::TimeZone::UTC;
        let today = jiff::civil::date(2026, 11, 17);
        assert_send(&client.measures().list(&tz).all());
        assert_send(&client.activity().list(today).all());
        let mut days = client.sleep_segments().per_day(today, &tz);
        assert_send(&days.next_day());
        assert_send(&client.intraday_activity().per_day(today, &tz).all());
    }
}
