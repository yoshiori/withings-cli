# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Neither crate is published on crates.io yet; entries collect here until the
first release.

### Added

- `withings`: a new library crate for a typed async client of the Withings
  API. Its core:
  - `Client` / `ClientBuilder` (access token or `TokenSource`, base URL,
    user agent, 30-second default timeout) and `Raw`, which calls any service
    and action and returns the envelope's `body` as JSON.
  - The request pipeline: form `POST`, the `{"status", "body", "error"}`
    envelope, one token renewal on status 401, status 601 returned as
    `Error::RateLimited` without a retry, and decoding errors that name the
    JSON path but never the value.
  - `Pages`: lazy paging over `more` / `offset`, stopped with
    `Error::InvalidResponse` after 100 pages, on a repeated offset, or on
    `more` without an offset.
  - `oauth`: `App` (authorize URL with a random `state`, code exchange,
    refresh), `parse_redirect` (also accepts a partial paste such as
    `<code>&state=...`), `Scope`, `TokenSet`, `TokenStore`,
    `MemoryTokenStore`, `FileTokenStore` (atomic save, mode 0600, lock file)
    and `RefreshingTokenSource` (saves each rotated refresh token before
    using it, safe across processes and cancellation). `TokenSet` reads the
    CLI's existing `tokens.json` (`expires_at` in Unix seconds).
- `withings`: typed endpoints and response models for everything the CLI
  fetches:
  - `Client::measures` (`measure getmeas`), `Client::activity`
    (`v2/measure getactivity`), `Client::sleep_summaries`
    (`v2/sleep getsummary`) and `Client::workouts` (`v2/measure
    getworkouts`), paged; `Client::sleep_segments` (`v2/sleep get`, one
    request per noon-to-noon sleep day) and `Client::intraday_activity`
    (`v2/measure getintradayactivity`, one request per day) through the new
    `PerDay` collector.
  - `DayRange` and `DayWindow`: days in a time zone become Unix
    `startdate` / `enddate` (the last day inclusive), or `startdateymd` /
    `enddateymd`, always both, an open end filled from `today` and
    `DEFAULT_SPAN_DAYS` (7). Neither the clock nor the system time zone is
    read.
  - `models`: `MeasureGroup` / `Measure`, `Activity`, `SleepSummary`,
    `Workout`, `SleepSegment`, `IntradaySample` / `IntradayEntry`, and the
    numeric enums `MeasureType`, `MeasureCategory` and `SleepState` (unknown
    codes parse to `Unknown(UnknownId)`). Unknown fields are kept in
    `extra()`, and `Serialize` writes back the keys that were sent, in the
    order they arrived, without adding `null`s.
  - The CLI's conversions, ported from `chrono` to `jiff`, which the CLI
    now uses: `scaled`,
    `parse_types`, `to_records` / `MeasureRecord` (the flat `measure`
    output), `dedup_segments` and `SleepSegment::to_local_row` (the
    `sleep-detail` output), `IntradayEntry::to_local_row` (the `intraday`
    output), and `OffsetDateTime` for local times.
- `spec/openapi.yaml`: Withings' OpenAPI document, downloaded 2026-12-06.
- `withings`: `DayRange::ymd_params`, the `startdateymd` / `enddateymd` /
  `lastupdate` form of the paged v2 services, for sending through `Raw` the
  same request a `DailyRequest` sends.
- `withings-cli`: rebuilt on the `withings` library with the architecture
  of `ouraring-cli` (async, `jiff`; `anyhow`, `chrono`, `tiny_http`, `uuid`
  and `url` are gone):
  - `login` (alias `auth`) with `--manual`, `--port`, `--timeout` and
    `--scopes`; the loopback listener binds `127.0.0.1` only, before the URL
    is shown, and the browser is opened unless `--manual` or
    `WITHINGS_NO_BROWSER` is set.
  - `logout`: deletes `tokens.json` and its `.lock` (the login is not
    revoked at Withings, whose revoke call needs a signed request).
  - Tokens are refreshed through `RefreshingTokenSource` over
    `FileTokenStore`: locked across processes, and each rotated refresh
    token saved before it is used. A `tokens.json` from earlier versions
    is read as it is and rewritten in the new shape at the next refresh.
  - `activity`, `sleep`, `workouts` and `raw` print items exactly as
    received (through `Raw`); `measure`, `sleep-detail` and `intraday` use
    the typed calls. Their output is byte for byte the old one, pinned by
    golden files generated from the previous implementation.
  - `client.env`: a malformed line is an error naming its line number (not
    its content), a warning when other users can read the file, and the
    client secret is redacted in `Debug`.
  - Errors on stderr as `withings: <what happened>; <what to do>`; a
    closed stdout ends output quietly with exit status 0.
  - Testing overrides read from the environment only:
    `WITHINGS_API_BASE_URL`, `WITHINGS_AUTHORIZE_URL`, `WITHINGS_TOKEN_URL`,
    `WITHINGS_NO_BROWSER`, `WITHINGS_NOW`.

### Changed

- The repository is a Cargo workspace: the CLI moved to `crates/withings-cli`
  (package `withings-cli`, binary still `withings`) and the library lives in
  `crates/withings`. The CLI's behaviour is unchanged.
- Licence: `MIT OR Apache-2.0` instead of MIT only.
- Minimum supported Rust version: 1.89.

### Breaking (`withings-cli`)

- The default output format is JSON Lines (`-f jsonl`), not a pretty JSON
  array; pass `-f json` for the old default. JSON Lines are flushed after
  each page or day, so a command that fails on a later page has already
  printed the earlier ones (the exit status is still 1).
- `activity`, `sleep`, `workouts`, `sleep-detail` and `intraday` default to
  `--since` 7 days before `--until` (8 days, as `ouraring`), not 6 (7 days).
  `measure` still has no default range.
- `auth` is renamed `login`; `auth` stays as an alias, so
  `withings auth --manual` still works.
- Dates must be written exactly `YYYY-MM-DD` (forms such as `2026-1-1` or
  `+2026-11-01`, accepted before, are refused), and the config directory
  ignores a relative `XDG_CONFIG_HOME`.
- Exit status 2 for semantic usage errors, not 1: `--since` after
  `--until`, an unknown `--types` name, a `raw` parameter that is not
  `key=value`, an invalid `raw` service or action, an invalid
  `WITHINGS_NOW`.
- `raw` without `-f` prints the body as one JSON document (pretty on a
  terminal, compact otherwise) instead of a one-element array; with an
  explicit `-f` it prints as before. Its service may no longer contain
  `..`, a query or anything but `[v2/]name`, and `action` may not be passed
  as a parameter.
- A malformed line in `client.env` is an error instead of being skipped,
  and `WITHINGS_CLIENT_ID` / `WITHINGS_CLIENT_SECRET` are required by every
  data command (before, only when a refresh was due).
