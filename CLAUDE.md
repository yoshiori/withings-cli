# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Commands

```sh
cargo build --workspace              # debug build (binary: target/debug/withings)
cargo test --workspace --all-features   # unit tests (#[cfg(test)] modules) and both crates' tests/ (wiremock)
cargo test measure::tests::          # one module's tests
cargo test scaled                    # tests whose name contains "scaled"
cargo test -p withings-cli --test golden  # the CLI against the old CLI's golden output
cargo fmt --all                      # CI runs `cargo fmt --all --check`
cargo clippy --workspace --all-targets --all-features -- -D warnings   # keep at zero warnings
cargo clippy -p withings --no-default-features --all-targets -- -D warnings  # library without TLS
cargo test -p withings --no-default-features   # includes tests/no_tls.rs
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
cargo package -p withings -p withings-cli --allow-dirty  # together: the CLI needs the unpublished lib
cargo +1.89 test --workspace --all-features    # MSRV, as CI runs it
cargo install --path crates/withings-cli   # install ~/.cargo/bin/withings
cargo run -p withings-cli -- measure --since 2026-11-01 -f table
```

Tests are pure. They never touch the real network or `~/.config/withings`: the library's tests talk to a local `wiremock` server, and the CLI's integration tests run the built binary with every URL pointed at one. To make code testable, put the logic in a pure function (it takes `&str`/`Value`/`DayRange`, and a `today` or `now` argument instead of reading the clock) and keep the I/O in `main.rs`, `data.rs` or `Client`.

## Architecture

A Cargo workspace (edition 2024, MSRV 1.89, lints set in the root `Cargo.toml`). `crates/withings` is the typed async library (see "Library architecture" below). `crates/withings-cli` (package `withings-cli`, binary `withings`) is the command-line tool built on it (see "CLI architecture"), shaped like `ouraring-cli` in oura-rs.

## CLI architecture (`crates/withings-cli/src/`)

`main.rs` only gathers the outside world (arguments, environment snapshot, today and the system time zone, whether stdout is a terminal, the standard streams) into `run::Context` / `run::Io` and maps the result to an exit code. Everything else takes those as arguments, so it is testable without the clock or the real home directory.

- `cli.rs`: clap definitions. The help texts are user documentation (`after_help` sections for configuration, output, days and exit status). `parse_date` accepts exactly `YYYY-MM-DD`. `-f/--format` is global and an `Option`: unset means JSON Lines, except for `raw`, which then prints one document. `auth` is a visible alias of `login`.
- `run.rs`: dispatches a command: plan first (usage errors before any I/O), then load the configuration and build the client.
- `plan.rs`: pure planners. `Days::resolve` checks the order of the ends as the library will fill them (`DayRange::days`: `--until` today, `--since` so that the range holds `DEFAULT_SPAN_DAYS` = 7 days, as ouraring), refuses `--since` after `--until` (exit 2) and returns the range with its open ends still open; `measure` keeps open ends open (no days means the whole history). `plan_daily` builds the form of `activity` / `sleep` / `workouts` with the library's `DayRange::ymd_params` (only `lastupdate` when it is given without days), then `data_fields`. `plan_raw` parses `key=value` and trims slashes around the service.
- `data.rs`: fetch and print. `measure` (typed `Client::measures`, then `to_records`), `sleep_detail` (typed `sleep_segments`, all days, then `dedup_segments` and `to_local_row`), `intraday` (typed, printed day by day) and `list` (`activity`, `sleep`, `workouts` through `Raw::list`, so items print exactly as received and a field the typed models guessed wrong cannot fail the command). `raw` goes through `Raw::call`.
- `output.rs`: `Printer` writes JSON Lines as items come and flushes at the end of each page or day (`end_batch`); `json` (one pretty array) and `table` are written by `finish`. `table` / `flatten` / `cell` are the old CLI's, unchanged. A closed pipe (`BrokenPipe`) is `Flow::Closed`: output stops quietly with exit 0.
- `config.rs`: `Env` snapshot, config directory (`$XDG_CONFIG_HOME/withings`, else `~/.config/withings`), the `client.env` parser (a malformed line is an error naming the line number, never its content), credential resolution (environment wins), the permission warning, the secret redacted in `Debug`. Only `load` touches the disk. `WITHINGS_API_BASE_URL`, `WITHINGS_AUTHORIZE_URL`, `WITHINGS_TOKEN_URL`, `WITHINGS_NO_BROWSER` and `WITHINGS_NOW` (pins the clock) exist for the integration tests and are read from the environment only.
- `connect.rs`: builds `App` (with endpoint overrides) and `Client` (`RefreshingTokenSource` over `FileTokenStore`, refreshing 5 minutes before expiry as the old CLI did).
- `login.rs`: `login` (loopback listener or `--manual` paste; `parse_redirect` checks `state` and accepts a partial paste, then the code is exchanged at once and the tokens saved; default scopes `user.info,user.metrics,user.activity`; no PKCE, Withings documents none) and `logout` (deletes `tokens.json` and its `.lock`; Withings' revoke needs a signed request the library does not make).
- `callback.rs`: the redirect listener, ported from ouraring: binds `127.0.0.1` before the URL is shown, a hand-written request-line parser (bounded to 8 KiB, 10 s per connection), 404 for other paths, 405 / 431, overall timeout.
- `error.rs`: `CliError`: `Usage` and the library's `InvalidArgument` exit 2, everything else 1; `ReauthRequired` / `Unauthorized` point to `withings login`, `RateLimited` explains the 10-minute polling limit and `--lastupdate`, `OAuth` suggests `withings login --manual` if it persists.

Output contract: data only on stdout, everything else on stderr as `withings: <what happened>; <what to do>`. Never print tokens, the client secret or the authorization code; the integration tests assert this on every run.

**Compatibility.** A `withings-pull` timer reads `measure --all --category all -f jsonl`, `sleep-detail --since D --until D -f jsonl` and `intraday --since D --until D -f jsonl` into files other tools consume, so their bytes must not change. `tests/golden/` holds the old (pre-library) CLI's output for fake bodies, generated by the old code (see its README; never regenerate them from the new code), and `tests/golden.rs` serves each body for exactly the form the old CLI sent and compares stdout in every format. This depends on serde_json's `preserve_order` in the CLI's `Cargo.toml`. An old `tokens.json` (Unix `expires_at`) is read by the library and rewritten at the next refresh.

`tests/cli.rs` runs the built binary (`CARGO_BIN_EXE_withings`) with a cleared environment, `XDG_CONFIG_HOME` / `HOME` in a tempdir, `TZ=Asia/Tokyo`, `WITHINGS_NOW` pinned and every URL pointed at wiremock; `tests/common` bounds every run with a timeout, matches request forms exactly (`FormIs`), and checks every run's output for secrets.

## Library architecture (`crates/withings/src/`)

Ported from `ouraring` (oura-rs): same module split, same conventions, adapted to Withings' protocol. One small module per concern:

- `client.rs`: `Client` (an `Arc<Inner>`, cheap to clone) and `ClientBuilder` (access token or `TokenSource`, base URL, user agent, 30 s timeout). `build` returns `Error::InvalidConfig` for a missing token source, a bad base URL or user agent.
- `http.rs`: the request pipeline (`Client::call_json`, crate-private) and the envelope decoding shared with `oauth::App` (`post_envelope`, `decode_envelope`, `decode`, `decode_value`).
- `auth.rs`: `AccessToken`, `RefreshToken`, `ClientSecret` (redacted `Debug`, no `Display`), `TokenSource` (also for `Arc<T>`, forwarding both methods), `StaticToken`, and the private `DynTokenSource` that type-erases a source so `Client` is not generic.
- `error.rs`: `Error`, `ReauthReason`, `Result`. `decode_reason.rs`: `DecodeReason` / `JsonKind` (ported unchanged).
- `pages.rs`: `Pages<T>` / `Page<T>`, the lazy pager over `more` (bool or 0/1) and `offset`. `MAX_PAGES` (100) pages, a repeated offset, or `more` without an offset end paging with `Error::InvalidResponse`; the pager is finished afterwards. Paging tests wrap calls in `within_test_timeout` so a looping pager fails instead of hanging.
- `raw.rs`: `Raw::call(service, action, params)` → the envelope's `body` as `Value`, and `Raw::list(.., list_key)` → `Pages<Value>`. `validate_service` allows only `[v2/]name` with `name` in `[A-Za-z0-9_]+` (no `..`, no leading slash, no query); `action` and, for `list`, `offset` may not be passed as parameters.
- `range.rs`: `DayRange` (inclusive civil days, either end open), `DayWindow`, `DEFAULT_SPAN_DAYS`, `SLEEP_DAY_START`, the crate-private `timestamp_params` / `ymd_params`, and `DayRange::ymd_params`, the public twin of the latter (the CLI sends it through `Raw`). The two date conventions:
  - Unix `startdate` / `enddate` (`measure getmeas`, and per day for `v2/sleep get` and `getintradayactivity`): the start of the first day and the last second of the last day in the given `TimeZone`. A local time in a DST gap is skipped, a fold takes the earlier instant (what the CLI's chrono `earliest()` did).
  - `startdateymd` / `enddateymd` (the paged v2 services): always both; an open end is `today`, an open start covers `DEFAULT_SPAN_DAYS`. With only `lastupdate` and no day, no dates are sent.
  - `day_windows`: one window per day; day D starts at D 00:00 + `day_start` (`SLEEP_DAY_START` = -12 h for sleep: a sleep day is the night that ends on it) and ends one second before the next.
- `endpoints.rs`: the typed `Client` methods and their request builders: `MeasureRequest` (`list(&tz)`), `DailyRequest<T>` (`list(today)`), `DayByDayRequest<T>` (`per_day(today, &tz)`), and `PerDay<T>` / `Day<T>`, which send one request per `DayWindow` (`startdate`, `enddate`, then `data_fields`) and consume a day only after it decoded.
- `models/`: one file per response; see "Models" below. `wire.rs` holds the key-order machinery.
- `offset_datetime.rs`: `OffsetDateTime` (an instant plus the offset to show it in), formatted as RFC 3339 with a numeric offset, exactly as the old CLI's chrono output.
- `spec_conformance.rs`: a `#[cfg(test)]` module (it needs the crate-private `FIELDS` / `KNOWN` lists) that reads `spec/openapi.yaml` with `yaml-rust2`; see "Spec conformance" below.
- `unknown.rs`: `UnknownValue`, held by `Scope::Unknown`, and `UnknownId`, held by the numeric enums.
- `oauth/`: see below.

### Models (`models/`)

- Structs come from `wire_model!` (in `models/mod.rs`): `#[non_exhaustive]`, `Debug, Clone, PartialEq`, public fields named after the JSON keys (`type` is `r#type`), a private `extra` map with `extra()`, and a private `KeyOrder`. Numeric codes come from `int_enum!`: known variants, `Unknown(UnknownId)`, `id`, `from_id`, `name` (`<prefix>_<id>` for unknown codes, as the CLI printed them), `FromStr` (name or any integer; `ParseNameError` lists the names), serde through the integer. No `Eq`/`Hash` on structs; no `Default`.
- **`Serialize` writes back what was sent**, unlike ouraring: the keys in the order they arrived (recorded while deserializing, through the deserializer's own `MapAccess`, so `serde_path_to_error` paths survive), absent optional fields stay absent (no `null`s), a key sent as `null` is written as `null`, fields set later come after. Equality ignores the order. This is what lets the CLI print items as received and keep its output byte for byte. Objects nested inside `extra` are `serde_json::Map`s, ordered only with serde_json's `preserve_order` (the CLI enables it; the library does not, it is a dev-dependency feature for the tests).
- Fields: the spec marks no response property as required. Plain (required) only where nothing works without the field and the CLI always required it: `MeasureGroup` `grpid`/`date`/`category`/`measures`, `Measure` `value`/`type`/`unit`, `SleepSegment` `startdate`/`enddate`. Everything else is `Option`. Fields whose presence depends on the device or `data_fields` (activity aggregates, summary and workout `data`, intraday values, sleep segments' `hr`/`rr`/...) are not modelled: they stay in `extra` (or `data` as a JSON object), where numbers keep their form (`0` stays `0`; a typed `f64` would write `0.0`). Integers are `i64` (`Measure::unit` is `i32`, the exponent), dates `jiff::civil::Date`, Unix times stay `i64` as sent.
- Looser than the spec, each documented on the type: `MeasureType` keeps 182/302/303 and `SleepState` keeps 4/5/15 `Unknown`, because naming them would rename the CLI's output (`KEPT_UNKNOWN` in the conformance test); `v2/sleep get`'s `series` is an array although the spec says object; `getsummary` is paged with `offset` although the spec does not list the parameter (`PARAMETERS_NOT_IN_SPEC`).
- Conversions that reproduce the CLI's output live next to their models: `measure::{scaled, parse_types, to_records}` (`MeasureRecord`: `date`, `grpid`, `category`, then the values sorted by name), `sleep_segment::{dedup_segments, SleepSegment::to_local_row}` (first of each (`startdate`, `enddate`, `state`, `model_id`), stable sort by (`startdate`, `model_id`); row `start`, `end`, `state` name or `null`, then the other keys as sent), `intraday::IntradayEntry::to_local_row` (`time`, then the sample as sent). The crate-private `segments_from_body` / `entries_from_body` keep the CLI's tolerance (no `series` array means no segments, non-object segments are skipped; intraday `{}`/`[]`/`null` is empty, a non-object value is an entry without values) and never put a key or value into an error.

### Adding an endpoint

1. Read its operation and response schema in `spec/openapi.yaml`.
2. Add the model in `models/<name>.rs` with `wire_model!` (stable fields only, `Option` unless nothing works without it, device-dependent values left to `extra`), export it from `models/mod.rs`, and add a fake fixture in `tests/fixtures/` (with a row in its README) plus a round-trip test in `tests/fixtures.rs`.
3. Add the `Client` method in `endpoints.rs`: a paged ymd service is `DailyRequest::new(self, service, action, list_key)`; a service that truncates ranges is a `DayByDayRequest` with a body decoder.
4. Add a wiremock test in `tests/endpoints.rs` asserting the exact form (and the `offset` of the second page, or each day's window).
5. Add the operation to `OPERATIONS` and the model to `models_match_their_schemas` in `spec_conformance.rs`.
6. Update the endpoint tables in `lib.rs` and the README, and the CHANGELOG.

### Fixtures and spec conformance

`tests/fixtures/` holds response bodies, all hand-written with fake values from the spec's examples and the CLI's old test shapes; its `README.md` says where each came from. Never record from a real account. `tests/fixtures.rs` parses each item and checks that writing it back gives the fixture text exactly.

`spec_conformance.rs` checks, as far as the Withings spec allows: each implemented operation's URL, `action`, every parameter sent and the list key; each model's fields are properties of its schema, and an instance synthesized from the schema parses, puts exactly the unmodelled properties in `extra`, and writes back unchanged; the `meastype` and sleep `state` tables equal the known codes plus `KEPT_UNKNOWN`. The spec has no `required` lists and describes some responses only in prose, so nothing stricter is checked.

### OAuth2 (`oauth/`)

- `app.rs`: `App` (client ID, `ClientSecret`, redirect URI; endpoints overridable with `with_endpoints`, which returns `Result`) runs authorize / exchange / refresh. Token requests are form posts of `action=requesttoken` to `v2/oauth2` with the secret in the form; the answer is the envelope. Status 601 is `Error::RateLimited`, any other non-zero status `Error::OAuth { status, message }`. `REFRESH_TOKEN_REJECTED` lists the statuses that mean "log in again".
- `state.rs`: the random `state` (`getrandom`, 256 bits, base64url), constant-time compare, `AuthorizationRequest`. `redirect.rs`: `parse_redirect`: checks `state`, turns an `error` parameter into `Error::AuthorizationFailed`, and accepts a full URL, `/path?query`, `?query`, the bare query, and a paste that lost `code=` (`<code>&state=...`, which a real login needed).
- `scope.rs`: `Scope` (`user.info`, `user.metrics`, `user.activity`, `user.sleepevents`, `Unknown`), sent comma-separated.
- `token_set.rs`: `TokenSet` (userid, access and refresh token, `expires_at`, scope) and its stored JSON shape, pinned by a golden test (flat; only ever add optional fields). Reading also accepts the CLI's current `tokens.json` (`expires_at` in Unix seconds, `userid` a string or number); the next save writes the new shape.
- `store.rs`: `TokenStore` (`load`, `save`, `lock` returning a `StoreLock`; default no-op lock; also for `Arc<S>`, forwarding `lock` too), `MemoryTokenStore`. `file_store.rs`: `FileTokenStore` (temp file + fsync + rename, 0600 / 0700, `File::lock` on `<path>.lock` in `spawn_blocking`).
- `refreshing.rs`: `RefreshingTokenSource`; clones share the `Arc`ed state mutex, so they act as one source. Its tests (fake clock via the `#[cfg(test)]` `with_clock`) live in `refreshing/tests.rs`.

The refresh ordering is the invariant everything else serves, the same as ouraring's. Withings rotates the refresh token on every refresh, so a refreshed token set that is not persisted locks the user out. Inside the in-process mutex, then the store's `lock()`:

1. Save tokens left unsaved by an earlier failed save (never refresh again).
2. Reload the store: if another source or process already refreshed, adopt.
3. Refresh; **save before** updating memory or returning. A failed save returns the error and keeps the tokens as `unsaved`.
4. A rejected refresh token (a status in `REFRESH_TOKEN_REJECTED`): reload once more (a store without a lock may have been rotated), else `Error::ReauthRequired`.

The critical section runs in a `tokio::spawn`ed task holding both guards, so a cancelled request cannot drop freshly refreshed tokens. Each safeguard has a test that fails without it (unsaved retry, mutex, reload, spawn, file lock, reload after rejection).

What Withings does not offer, from `spec/openapi.yaml` (downloaded 2026-12-06; see `spec/README.md`):

- **PKCE**: not documented. The authorize operation (`https://account.withings.com/oauth2_user/authorize2`) lists only `response_type`, `client_id`, `state`, `scope`, `redirect_uri` and `mode`; the token request schemas (`TokenRequestWithClientSecret`, `TokenRequestRefreshWithClientSecret`) have no `code_verifier`. None is sent.
- **Revoke**: documented, but not with the client secret. Operation `oauth2-revoke` is `action=revoke` on `v2/oauth2` with `client_id`, `nonce`, `signature` and `userid` (a signed request: nonce from `signaturev2-getnonce`, HMAC per the "Signature hash protocol" page outside the spec). Not implemented; a logout deletes the local tokens.
- **Which status means "refresh token invalid"**: not documented. The spec's "Response Status" section only gives families; `REFRESH_TOKEN_REJECTED` uses its "Authentication failed" codes (100..102, 200, 401). Any other status from the token endpoint is returned unchanged and keeps the stored tokens.

### Request pipeline (`http.rs`)

1. Get a token from the `TokenSource`.
2. `POST {base_url}/{service}` with the form `action=<action>&<params>`, `Authorization: Bearer` and `User-Agent`.
3. A non-success HTTP status is `Error::HttpStatus` (body truncated to 1 KiB). Withings itself answers HTTP 200 and puts the status in the envelope.
4. Envelope status 401: call `renew(&rejected)` once; a different token is retried once (the whole form again), otherwise `Error::Unauthorized`. A second 401 is never renewed again.
5. Status 601: `Error::RateLimited` at once. No sleep, no retry: the limit is about one request per user per 10 minutes.
6. Any other non-zero status: `Error::Api { status, message }` (message truncated to 1 KiB). The `body` of a failed call is never decoded.
7. Status 0: decode `body` with `serde_path_to_error`. `Error::Decode` carries the JSON path from the envelope root (`body.series[1].date`, plus the field name for a missing field) and a `DecodeReason`, never the body or serde's message: serde quotes the failing value, which is health data. The canary test (`http::tests::decode_errors_never_show_the_value_that_failed`) checks `Display`, `Debug` and the `source()` chain.

### Errors (`error.rs`)

- `Display` and `Error` are written by hand (no `thiserror`): `Transport`, `TokenSource` and `TokenStore` name the wrapped error's message, and `source()` returns *its* source, so a chain walk prints each message once; `Decode` shows the path and its `DecodeReason` and has no source.
- No user data reaches an error: `HttpStatus { body }` keeps at most 1 KiB of a *non-2xx* body, `Unauthorized` / `RateLimited` / `Api` / `OAuth` keep Withings' `error` message (at most 1 KiB), never the `body`.
- `Display` texts are not stable API. Anything a caller may branch on gets a field: the envelope `status` (`Error::status()`), `ReauthReason`.
- All variants are `#[non_exhaustive]`. The only public constructors are `token_source` / `token_store`, for trait implementors.
- Every fallible public function has `# Errors` (clippy `missing_errors_doc`); link to `Error#errors-of-a-request` instead of repeating the list.

### Library conventions

- TDD; tests are pure or use `wiremock` on localhost. No real network, no real clock in logic (inject it, as `RefreshingTokenSource::with_clock` does), no `~/.config`. Fake tokens and secrets only.
- `reqwest` / `tokio` types must not appear in the public API.
- Never print or log tokens or client secrets; types holding them redact them in `Debug`.
- `spec/openapi.yaml` is the source of truth; never edit it by hand.

## Withings API behavior that shapes the code

- Register apps on **Europe Cloud**; US Cloud requires a contract. Withings rejects a `localhost` callback because its servers fetch the callback URL to check it. In practice this means `withings login --manual` with a public HTTPS redirect. Authorization codes expire after 30 seconds, so the code is exchanged right away.
- Access tokens last 3 hours. The refresh token is **rotated on every refresh**, so the new token must be saved (`RefreshingTokenSource` saves it before using it).
- Rate limit is about one request per user every 10 minutes for polling (status 601). Use `--lastupdate` for incremental fetches.
- Data synced in from Apple Health (HealthKit) does **not** show up in the daily aggregate endpoints (`v2/sleep getsummary`, `v2/measure getactivity`). These return empty for it. The data is available from `v2/sleep get` (per-segment sleep) and `v2/measure getintradayactivity`. Request long `v2/sleep get` ranges one day at a time, because long ranges come back truncated.
