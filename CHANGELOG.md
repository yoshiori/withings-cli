# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-06

### Added

- `withings sync --out DIR` (`withings-cli`): keeps a local copy of the
  account as JSON Lines files, for other tools to read, replacing the
  `withings-pull` shell script:
  - `measurements.jsonl`, `sleep/YYYY-MM-DD.jsonl` and
    `intraday/YYYY-MM-DD.jsonl` hold byte for byte what
    `measure --all --category all`, `sleep-detail --since D --until D` and
    `intraday --since D --until D` print with `-f jsonl` (the same code
    produces them). Measurements are fetched whole every run; sleep and
    intraday refetch the last `--days` days (default 3), or back to
    `--since`, one request per day, each day written as it arrives. An empty
    measurement history or an empty day keeps what is stored.
  - `activity.jsonl` (`v2/measure getactivity`) and `workouts.jsonl`
    (`v2/measure getworkouts`): items as Withings sent them, keys in the
    order received. The first run starts at `--since`, later runs 7 days
    before the newest stored date. Activity is fetched 180 days per request
    (Withings answers longer ranges with two differing items per day).
    Workouts merge by `id`; inside the requested days, activity is replaced
    by the response.
  - `--only` selects parts, `--quiet` silences success.
  - As in `ouraring sync`: atomic file replacement, no rewrite of unchanged
    files, an exclusive lock (`.withings-sync.lock`), leftover temporary
    files removed, new directories 0700 and written files 0600 (an existing
    directory keeps its mode), corrupt stored lines reported by line number
    and never dropped, a failing part leaves its files alone while the
    others sync (exit 1), and the rate limit or a login error stops the run.

## [0.1.0] - 2026-12-06

The first release of both crates: `withings`, a new library, and
`withings-cli`, the command-line tool rebuilt on it. Until now the CLI was a
single crate installed from git (also numbered 0.1.0, never published); see
[Breaking changes](#breaking-changes-since-the-unreleased-single-crate-cli)
if you used it.

### Added

- `withings`, a typed async client for the Withings API:
  - `Client` / `ClientBuilder` (an access token or a `TokenSource`, base
    URL, user agent, 30-second default timeout) and `Raw`, which calls any
    service and action and returns the envelope's `body` as JSON.
  - The request pipeline: form `POST`, the `{"status", "body", "error"}`
    envelope, one token renewal on status 401, status 601 returned as
    `Error::RateLimited` without a retry, and decoding errors that name the
    JSON path and a `DecodeReason` but never the value.
  - Typed calls for everything the CLI fetches: `measures()` (`measure
    getmeas`), `activity()` (`v2/measure getactivity`), `sleep_summaries()`
    (`v2/sleep getsummary`) and `workouts()` (`v2/measure getworkouts`),
    paged lazily through `Pages` over `more` / `offset` (stopped with
    `Error::InvalidResponse` after 100 pages, on a repeated offset, or on
    `more` without an offset); `sleep_segments()` (`v2/sleep get`, one
    request per noon-to-noon sleep day) and `intraday_activity()`
    (`v2/measure getintradayactivity`, one request per day) through
    `PerDay`.
  - `DayRange` and `DayWindow`: days in a time zone become Unix
    `startdate` / `enddate` (the last day included), or `startdateymd` /
    `enddateymd`, always both, an open end filled from `today` and an open
    start so that the range holds `DEFAULT_SPAN_DAYS` (7) days.
    `DayRange::ymd_params` gives that form for `Raw` requests. Neither the
    clock nor the system time zone is read.
  - `models`: `MeasureGroup` / `Measure`, `Activity`, `SleepSummary`,
    `Workout`, `SleepSegment`, `IntradaySample` / `IntradayEntry`, and the
    numeric enums `MeasureType`, `MeasureCategory` and `SleepState`
    (unknown codes parse to `Unknown`). Unknown fields are kept in
    `extra()`, and `Serialize` writes back the keys that were sent, in the
    order they arrived, without adding `null`s. The conversions the CLI
    prints: `scaled`, `parse_types`, `to_records` / `MeasureRecord`,
    `dedup_segments`, `SleepSegment::to_local_row`,
    `IntradayEntry::to_local_row`, and `OffsetDateTime` for local times.
  - `oauth`: `App` (authorize URL with a random `state`, code exchange,
    refresh), `parse_redirect` (checks `state` before an `error` parameter,
    so a forged error redirect is `Error::StateMismatch`; accepts a partial
    paste such as `<code>&state=...`, taking only a first item without `=`
    as the code; no error message contains the code), `Scope`, `TokenSet`,
    `TokenStore`, `MemoryTokenStore`, `FileTokenStore` (atomic save, mode
    0600, lock file) and `RefreshingTokenSource` (saves each rotated
    refresh token before using it, safe across processes and
    cancellation). `TokenSet` reads the CLI's existing `tokens.json`
    (`expires_at` in Unix seconds).
  - `Error`, `ReauthReason`, `DecodeReason` and `JsonKind`. Every public
    enum, every struct variant and every model is `#[non_exhaustive]`.
  - A documented stability policy: semver for the crate's own API, with
    model corrections released in minor versions under a "Model
    corrections" heading. The crate documentation and README say what has
    been checked: the measure, sleep-segment and intraday paths reproduce
    the previous CLI's output byte for byte; `Activity`, `SleepSummary` and
    `Workout` follow the OpenAPI document only.
- `withings-cli`, rebuilt on the library with the architecture of
  `ouraring-cli` (async, `jiff`; `anyhow`, `chrono`, `tiny_http`, `uuid`
  and `url` are gone):
  - `login` (alias `auth`) with `--manual`, `--port`, `--timeout` and
    `--scopes`; the loopback listener binds `127.0.0.1` only, before the URL
    is shown, and the browser is opened unless `--manual` or
    `WITHINGS_NO_BROWSER` is set. A redirect with the wrong `state` is
    refused, error redirects included.
  - `logout`: deletes `tokens.json` and its `.lock` (the login is not
    revoked at Withings, whose revoke call needs a signed request).
  - Tokens are refreshed through `RefreshingTokenSource` over
    `FileTokenStore`: locked across processes, each rotated refresh token
    saved before it is used. A `tokens.json` from the single-crate CLI is
    read as it is and rewritten in the new shape at the next refresh.
  - `activity`, `sleep`, `workouts` and `raw` print items as received
    (through `Raw`); `measure`, `sleep-detail` and `intraday` use the typed
    calls. Their `-f jsonl`, `-f json` and `-f table` output is byte for
    byte the single-crate CLI's, pinned by golden files generated from it.
  - `client.env`: a warning when other users can read or write it, and the
    client secret redacted in `Debug`.
  - Messages on stderr as `withings: <what happened>; <what to do>`; a
    closed stdout ends output quietly with exit status 0.
  - Testing overrides read from the environment only:
    `WITHINGS_API_BASE_URL`, `WITHINGS_AUTHORIZE_URL`, `WITHINGS_TOKEN_URL`,
    `WITHINGS_NO_BROWSER`, `WITHINGS_NOW`.
  - Its own README, the crates.io page: setup, every command, output, exit
    status and the Withings limits.
- `spec/openapi.yaml`: Withings' OpenAPI document, downloaded 2026-12-06,
  for the library's conformance tests. It is not shipped in the packages.

### Changed

- The repository is a Cargo workspace: the CLI moved to
  `crates/withings-cli` (package `withings-cli`, binary still `withings`)
  and the library lives in `crates/withings`.
- Licence: `MIT OR Apache-2.0` instead of MIT only.
- Minimum supported Rust version: 1.89.

### Breaking changes since the unreleased single-crate CLI

For users of the `withings` binary installed from git before the rebuild.
Unchanged: the output of `measure --all --category all -f jsonl`,
`sleep-detail ... -f jsonl` and `intraday ... -f jsonl`, a well-formed
`client.env`, an existing `tokens.json`, `withings auth --manual`, and the
default range (the last 7 days: `--since` 6 days before `--until`).

- The default output format is JSON Lines (`-f jsonl`), not a pretty JSON
  array; pass `-f json` for the old default. JSON Lines are flushed after
  each page or day, so a command that fails on a later page has already
  printed the earlier ones (the exit status is still 1).
- `auth` is renamed `login`; `auth` stays as an alias.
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
- A malformed line in `client.env` is an error naming its line number
  instead of being skipped, and `WITHINGS_CLIENT_ID` /
  `WITHINGS_CLIENT_SECRET` are required by every data command (before,
  only when a refresh was due).

[Unreleased]: https://github.com/yoshiori/withings-cli/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/yoshiori/withings-cli/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/yoshiori/withings-cli/releases/tag/v0.1.0
