# withings

Typed async Rust client for the [Withings API](https://developer.withings.com/api-reference/).

This is an unofficial project and is not affiliated with Withings.

**Status:** under construction and not yet published. The client, the
request pipeline, errors, paging, the OAuth2 login with token storage and
refresh, and typed calls for body measurements, daily activity, sleep
summaries, workouts, sleep segments and minute-level activity are in place.
`Client::raw()` calls any other service and returns its body as
`serde_json::Value`. The `withings` command-line tool lives in the
[`withings-cli`](https://github.com/yoshiori/withings-cli) crate.

## Example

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

| Method | Withings call | Returns |
|---|---|---|
| `measures()` | `measure getmeas` | `Pages<MeasureGroup>` |
| `activity()` | `v2/measure getactivity` | `Pages<Activity>` |
| `sleep_summaries()` | `v2/sleep getsummary` | `Pages<SleepSummary>` |
| `workouts()` | `v2/measure getworkouts` | `Pages<Workout>` |
| `sleep_segments()` | `v2/sleep get`, one request per night | `PerDay<SleepSegment>` |
| `intraday_activity()` | `v2/measure getintradayactivity`, one request per day | `PerDay<IntradayEntry>` |
| `raw()` | any service and action | `serde_json::Value` |

The time zone and `today` are always arguments; the crate never reads the
clock or the system time zone. Data synced in from Apple Health appears only
in `sleep_segments()` and `intraday_activity()`.

For a login that lasts, run the OAuth2 flow once (`oauth::App`) and let
`oauth::RefreshingTokenSource` refresh the tokens; see the `oauth` module
documentation.

## Features

- Models that never break on new data and write back what Withings sent:
  unknown fields are kept in `extra()`, unknown codes (measure types, sleep
  states) parse to `Unknown`, and `Serialize` writes the same keys in the
  order they arrived. Objects nested in `extra()` keep their order when
  serde_json's `preserve_order` feature is on.
- Both of Withings' date conventions handled: Unix `startdate` / `enddate`
  from days in a time zone (the last day inclusive), and `startdateymd` /
  `enddateymd`, which these services require together.
- Errors that say what to do. Withings answers HTTP 200 with a `status` in
  the body; status 401 gives the token source one chance to renew the token,
  and status 601 (rate limited) is returned at once instead of retried.
- Lazy paging over Withings' `more` / `offset`, with a cap so a runaway
  answer cannot loop forever, and day-by-day fetching for the services that
  truncate long ranges.
- Decoding errors name the JSON path, never the value: responses are health
  data.
- OAuth2 login, a token file (mode 0600) and token refresh that is safe
  across processes, since Withings rotates the refresh token on every
  refresh. The token file of the `withings` CLI before this crate is read as
  is.

## Requirements

- A Tokio 1.x runtime with IO and time enabled. Requests made outside one panic.
- Rust 1.89 or later (checked in CI).
- HTTPS comes from the default `rustls` feature. With `default-features = false`
  and no TLS feature, only plain-`http` base URLs work; see "Features" in the
  crate documentation.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
