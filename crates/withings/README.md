# withings

[![crates.io](https://img.shields.io/crates/v/withings.svg)](https://crates.io/crates/withings)
[![docs.rs](https://docs.rs/withings/badge.svg)](https://docs.rs/withings)

Typed async Rust client for the [Withings API](https://developer.withings.com/api-reference/).

This is an unofficial project and is not affiliated with Withings.

**Status:** 0.x: the API may change before 1.0. The models follow Withings'
OpenAPI document; some were checked only against it (see
[What has been checked](#what-has-been-checked)). For a command-line tool
built on this crate, see [`withings-cli`](https://crates.io/crates/withings-cli).

## Install

```sh
cargo add withings
cargo add tokio --features macros,rt-multi-thread
cargo add serde_json   # only for the example below
```

## Example

Weight and body fat of November, with an OAuth2 access token:

```rust,no_run
use withings::DayRange;
use withings::jiff::{civil::date, tz::TimeZone};
use withings::models::{MeasureCategory, MeasureType, to_records};

#[tokio::main]
async fn main() -> withings::Result<()> {
    let client = withings::Client::builder()
        .access_token("my-oauth-access-token")
        .user_agent("my-app/1.0")
        .build()?;
    let tz = TimeZone::UTC;
    let groups = client
        .measures()
        .days(DayRange::new(Some(date(2026, 11, 1)), Some(date(2026, 11, 30))))
        .types([MeasureType::Weight, MeasureType::FatRatio])
        .category(MeasureCategory::Real)
        .list(&tz)
        .all()
        .await?;
    // For example {"date":"2026-11-16T23:00:00+00:00","grpid":2,"category":"real","fat_ratio":18.5,"weight":68.45}
    for record in to_records(&groups, &tz) {
        println!("{}", serde_json::to_string(&record).unwrap());
    }
    Ok(())
}
```

For a login that lasts, run the OAuth2 flow once and let a
`RefreshingTokenSource` refresh the tokens; see [OAuth2](#oauth2-and-token-storage).

## Endpoints

| Method | Withings call | Returns | Days are sent as |
|---|---|---|---|
| `measures()` | `measure getmeas` | `Pages<MeasureGroup>` | Unix `startdate` / `enddate`, only the ends given |
| `activity()` | `v2/measure getactivity` | `Pages<Activity>` | `startdateymd` / `enddateymd`, always both |
| `sleep_summaries()` | `v2/sleep getsummary` | `Pages<SleepSummary>` | `startdateymd` / `enddateymd`, always both |
| `workouts()` | `v2/measure getworkouts` | `Pages<Workout>` | `startdateymd` / `enddateymd`, always both |
| `sleep_segments()` | `v2/sleep get` | `PerDay<SleepSegment>` | one request per night, noon to noon |
| `intraday_activity()` | `v2/measure getintradayactivity` | `PerDay<IntradayEntry>` | one request per calendar day |
| `raw()` | any service and action | `serde_json::Value` | as you pass them |

- Days are a `DayRange` of civil dates, both ends included. The services
  that need both ends fill an open end with `today` and an open start so
  that the range holds `DEFAULT_SPAN_DAYS` (7) days. The time zone and
  `today` are always arguments: the crate never reads the clock or the
  system time zone.
- `Pages` are fetched lazily and follow Withings' `more` / `offset`; paging
  that does not end (more than 100 pages, a repeated offset) is an error.
  `PerDay` makes one request per day, because `v2/sleep get` truncates long
  ranges.
- Data synced in from Apple Health (HealthKit) is missing from the daily
  aggregates (`activity()`, `sleep_summaries()`); it appears only in
  `sleep_segments()` and `intraday_activity()`.
- Withings allows about one polling request per user every 10 minutes.
  Pass `lastupdate` to fetch only what changed.

## Models

- Unknown fields are kept in `extra()`, and unknown numeric codes (measure
  types, sleep states) parse to an `Unknown` variant, so new data does not
  break parsing.
- `Serialize` writes back what Withings sent: the same keys, in the order
  they arrived, without adding `null`s. Objects nested in `extra()` keep
  their order when serde_json's `preserve_order` feature is enabled.
- Values whose presence depends on the device (most measurements, the
  `data` of summaries and workouts) are not typed fields; they stay in
  `extra()` or a JSON object, with numbers as sent.
- Conversions for flat output: `to_records` (measure groups to one record
  per group with named, scaled values), `dedup_segments` and
  `SleepSegment::to_local_row`, `IntradayEntry::to_local_row`.

## What has been checked

- **Measures, sleep segments and intraday activity.** These paths
  (`measures()` with `to_records`, `sleep_segments()` with `dedup_segments`
  and `to_local_row`, `intraday_activity()` with `to_local_row`) replace the
  code of the earlier single-crate `withings` CLI. Golden tests pin that,
  for the response shapes that CLI was written for (with fake values), the
  `withings` CLI built on this crate prints exactly the same bytes as
  before.
- **`Activity`, `SleepSummary` and `Workout`** come from the OpenAPI
  document and have not been checked against real responses. A test
  synthesizes an instance of each schema and parses it, but the document
  marks no field as required and describes some responses only in prose. If
  one of them fails to decode, `Client::raw()` returns the same response as
  JSON.
- This crate has not yet been run against a real Withings account itself;
  all of its tests use a local mock server.
- **A rejected refresh token.** Withings does not document which status its
  token endpoint returns for an invalid refresh token. The crate treats the
  statuses the document files under "Authentication failed" (100 to 102,
  200 and 401) as "log in again" (`Error::ReauthRequired`); any other status
  is returned as `Error::OAuth` and keeps the stored tokens.

## Stability

The crate follows [Semantic Versioning](https://semver.org) for its own API:
`Client`, `ClientBuilder`, the request builders, `Pages`, `PerDay`, `Raw`,
`DayRange`, `Error` and the types it carries, `TokenSource`,
`OffsetDateTime` and the `oauth` module. Before 1.0, a 0.x minor release may
break them, as Cargo allows; every break is listed in the CHANGELOG with
migration notes. Error messages (`Display`) are not part of the API: branch
on variants and fields.

One exception: the response models (`models`) mirror Withings' API, which
this crate does not control. When the API changes, or real data shows that a
model disagrees with it, the model is corrected in a minor release, even
where that changes a field's type (`T` to `Option<T>`, say), and listed
under a "Model corrections" heading in the CHANGELOG. The alternative would
be an `Error::Decode` that no user of the crate can fix. New fields and enum
variants are not breaking: models and enums are `#[non_exhaustive]`. Until a
correction is released, use `extra()`, the `Unknown` variants, or
`Client::raw()`.

## Errors

Every failure is an `Error` whose message says what happened and what to do.
Withings answers HTTP 200 and puts the outcome in a `status` field:

- Status 401 gives the token source one chance to supply a new token (the
  request is retried once); otherwise `Error::Unauthorized`.
- Status 601 is `Error::RateLimited`, returned at once and never retried.
- Any other non-zero status is `Error::Api { status, .. }`.
- A response that does not match its model is `Error::Decode`, which names
  the JSON path and a `DecodeReason`, never the value: responses are health
  data.
- `Error::ReauthRequired` means the stored login cannot be used any more.

## OAuth2 and token storage

The `oauth` module runs Withings' authorization-code flow:
`App::authorize` gives the login URL (with a random `state`),
`parse_redirect` checks the `state` (error redirects included) and extracts
the code, `App::exchange_code` turns it into tokens, a `FileTokenStore`
keeps them (mode 0600, written atomically, with a lock file), and a
`RefreshingTokenSource` hands them to the `Client` and refreshes them.

- Register the application on Withings' **Europe Cloud** (the public API;
  US Cloud needs a contract). Withings fetches the callback URL to check
  it, so it must be reachable from the internet; `localhost` is refused.
- The authorization code is valid for 30 seconds: exchange it right away.
- Access tokens last 3 hours. The refresh token is rotated on every
  refresh, so the new tokens are saved before they are used, and processes
  sharing a token file refresh one at a time.
- `parse_redirect` accepts the full redirect URL, its query, or a partial
  copy such as `<code>&state=...` (only a first item without `=` is taken
  as the code). No error message contains the code.
- Not implemented: PKCE (Withings documents none), and revoking a login
  (Withings' revoke call needs a signed request, not the client secret).
  Delete the stored tokens to log out.
- Tokens and the client secret are redacted in `Debug`, have no `Display`
  and never appear in errors.

## Requirements

- A Tokio 1.x runtime with IO and time enabled. Requests made outside one panic.
- Rust 1.89 or later (checked in CI). The MSRV may be raised in a minor release.
- HTTPS comes from the default `rustls` feature. With `default-features = false`
  and no TLS feature, only plain-`http` base URLs work; see "Features" in the
  crate documentation.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
