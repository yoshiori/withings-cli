//! Typed async client for the [Withings API](https://developer.withings.com/api-reference/).
//!
//! This is an unofficial project and is not affiliated with Withings.
//!
//! # Example
//!
//! Read the weight measurements of November with an OAuth2 access token:
//!
//! ```no_run
//! # async fn run() -> withings::Result<()> {
//! use withings::DayRange;
//! use withings::jiff::{civil::date, tz::TimeZone};
//! use withings::models::{MeasureCategory, MeasureType};
//!
//! let client = withings::Client::builder()
//!     .access_token("my-oauth-access-token")
//!     .user_agent("my-app/1.0")
//!     .build()?;
//! // The user's time zone, such as `TimeZone::system()` (jiff's `tz-system` feature).
//! let tz = TimeZone::fixed(withings::jiff::tz::offset(9));
//! let mut groups = client
//!     .measures()
//!     .days(DayRange::new(Some(date(2026, 11, 1)), Some(date(2026, 11, 30))))
//!     .types([MeasureType::Weight])
//!     .category(MeasureCategory::Real)
//!     .list(&tz);
//! while let Some(group) = groups.next().await? {
//!     for measure in &group.measures {
//!         println!("{} {}: {}", group.date, measure.r#type, measure.scaled());
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! For a login that lasts, run the OAuth2 flow once and let a
//! [`oauth::RefreshingTokenSource`] keep the tokens fresh; see [`oauth`].
//!
//! # Endpoints
//!
//! | Method | Service and action | Returns | Days are sent as |
//! |---|---|---|---|
//! | [`Client::measures`] | `measure getmeas` | [`Pages`]`<`[`MeasureGroup`](models::MeasureGroup)`>` | Unix `startdate` / `enddate` (only the ends given) |
//! | [`Client::activity`] | `v2/measure getactivity` | [`Pages`]`<`[`Activity`](models::Activity)`>` | `startdateymd` / `enddateymd` (always both) |
//! | [`Client::sleep_summaries`] | `v2/sleep getsummary` | [`Pages`]`<`[`SleepSummary`](models::SleepSummary)`>` | `startdateymd` / `enddateymd` (always both) |
//! | [`Client::workouts`] | `v2/measure getworkouts` | [`Pages`]`<`[`Workout`](models::Workout)`>` | `startdateymd` / `enddateymd` (always both) |
//! | [`Client::sleep_segments`] | `v2/sleep get` | [`PerDay`]`<`[`SleepSegment`](models::SleepSegment)`>` | one request per sleep day, noon to noon |
//! | [`Client::intraday_activity`] | `v2/measure getintradayactivity` | [`PerDay`]`<`[`IntradayEntry`](models::IntradayEntry)`>` | one request per calendar day |
//! | [`Client::raw`] | any | [`serde_json::Value`] | as you pass them |
//!
//! Days are a [`DayRange`] of civil dates; the time zone and, where an open
//! end must be filled, `today` are arguments, never read from the system by
//! this crate. Data synced in from Apple Health appears only in
//! `sleep_segments` and `intraday_activity`, not in the daily aggregates.
//!
//! # Overview
//!
//! - [`Client`] issues requests. Every Withings call is a form `POST` of an
//!   `action` and its parameters to a service such as `measure` or
//!   `v2/sleep`; [`Raw`] sends any of them and returns the body as JSON.
//! - Lists are [`Pages`]: fetched lazily, following Withings' `more` /
//!   `offset`, and stopped with an error if paging does not end. Services
//!   that truncate long ranges are fetched one day at a time with
//!   [`PerDay`].
//! - [`models`] holds the response types. They keep unknown fields and codes
//!   instead of failing, and write back exactly what Withings sent, in the
//!   same key order; see the module for the rules and where they differ
//!   from the spec.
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
//! # What has been checked
//!
//! - [`Client::measures`] with [`models::to_records`],
//!   [`Client::sleep_segments`] with [`models::dedup_segments`] and
//!   [`SleepSegment::to_local_row`](models::SleepSegment::to_local_row), and
//!   [`Client::intraday_activity`] with
//!   [`IntradayEntry::to_local_row`](models::IntradayEntry::to_local_row)
//!   replace the code of the earlier single-crate `withings` CLI. Golden tests
//!   pin that, for the response shapes that CLI was written for (with fake
//!   values), the CLI built on this crate prints exactly the same bytes.
//! - [`Activity`](models::Activity), [`SleepSummary`](models::SleepSummary)
//!   and [`Workout`](models::Workout) come from Withings' OpenAPI document and
//!   have not been checked against real responses. If one fails to decode,
//!   [`Client::raw`] returns the same response as JSON.
//! - The crate has not yet been run against a real Withings account; its
//!   tests use a local mock server.
//! - Withings does not document the status of a rejected refresh token; see
//!   [`ReauthReason::RefreshTokenRejected`] for the statuses treated as one.
//!
//! # Stability
//!
//! The crate follows [Semantic Versioning](https://semver.org) for its own
//! API: [`Client`], [`ClientBuilder`], the request builders, [`Pages`],
//! [`PerDay`], [`Raw`], [`DayRange`], [`Error`] and the types it carries,
//! [`TokenSource`], [`OffsetDateTime`] and [`oauth`]. Before 1.0, a 0.x minor
//! release may break them, as Cargo allows; every break is listed in the
//! CHANGELOG. Error messages (`Display`) are not part of the API: branch on
//! variants and fields.
//!
//! One exception: the response [`models`] mirror Withings' API, which this
//! crate does not control. When the API changes, or real data shows that a
//! model disagrees with it, the model is corrected in a minor release, even
//! where that changes a field's type, and listed under "Model corrections"
//! in the CHANGELOG; otherwise users would get an [`Error::Decode`] they
//! cannot fix. New fields and enum variants are not breaking: models and
//! enums are `#[non_exhaustive]`. Until a correction is released, use
//! `extra()`, the `Unknown` variants, or [`Client::raw`].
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
/// API ([`oauth::TokenSet::expires_at`], [`DayRange`], the time zone of
/// every conversion to local time).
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
