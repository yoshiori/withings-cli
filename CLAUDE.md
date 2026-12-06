# CLAUDE.md

Guidance for Claude Code (and other contributors) working in this repository.

`withings` is an unofficial, typed async Rust client for the Withings API;
`withings-cli` is a small command-line tool (binary `withings`) built on it.
Both are built in the same shape as `ouraring` / `ouraring-cli` in the sibling
repository oura-rs, which is the model for conventions.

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
cargo semver-checks -p withings   # API vs the newest crates.io release (CI job `semver`)
cargo +1.89 test --workspace --all-features    # MSRV, as CI runs it
cargo install --path crates/withings-cli   # install ~/.cargo/bin/withings
cargo run -p withings-cli -- measure --since 2026-11-01 -f table
cargo package --list -p withings --allow-dirty   # check what ships to crates.io (same for -p withings-cli)
cargo publish --dry-run -p withings              # the CLI's dry run cannot resolve the unpublished library
```

MSRV is 1.89 (checked in CI); develop on stable. There is no `rust-toolchain.toml`.

## Repository layout

- `Cargo.toml`: workspace root (edition 2024, MSRV 1.89); shared package metadata and lints
- `crates/withings/`: the library crate
- `crates/withings-cli/`: the CLI crate (package `withings-cli`, binary `withings`)
- `spec/openapi.yaml`: Withings' OpenAPI document, the source of truth for
  services, parameters and fields (see `spec/README.md`). It is Withings'
  material, so it is not in either package; the library's spec checks skip
  themselves in a packaged copy (see "Fixtures and spec conformance").
- `.github/workflows/ci.yml`: fmt, clippy (also the library without TLS),
  test (stable and MSRV, also the library without TLS), doc, package,
  semver (`cargo semver-checks` of `withings` against its newest crates.io release)
- `LICENSE-MIT`, `LICENSE-APACHE`: symlinked into each crate so they ship in the package
- `CHANGELOG.md`: Keep a Changelog; add entries under `[Unreleased]`

## Library architecture (`crates/withings/src/`)

Ported from `ouraring` (oura-rs): same module split, same conventions, adapted to Withings' protocol. One small module per concern:

- `client.rs`: `Client` (an `Arc<Inner>`, cheap to clone) and `ClientBuilder` (access token or `TokenSource`, base URL, user agent, 30 s timeout). `build` returns `Error::InvalidConfig` for a missing token source, a bad base URL or user agent.
- `http.rs`: the request pipeline (`Client::call_json`, crate-private) and the envelope decoding shared with `oauth::App` (`post_envelope`, `decode_envelope`, `decode`, `decode_value`).
- `auth.rs`: `AccessToken`, `RefreshToken`, `ClientSecret` (redacted `Debug`, no `Display`), `TokenSource` (also for `Arc<T>`, forwarding both methods), `StaticToken`, and the private `DynTokenSource` that type-erases a source so `Client` is not generic.
- `error.rs`: `Error`, `ReauthReason`, `Result`. `decode_reason.rs`: `DecodeReason` / `JsonKind` (ported from ouraring; the struct variants are `#[non_exhaustive]`, pinned by compile-fail doctests).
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

`spec_conformance.rs` checks, as far as the Withings spec allows: each implemented operation's URL, `action`, every parameter sent and the list key; each model's fields are properties of its schema, and an instance synthesized from the schema parses, puts exactly the unmodelled properties in `extra`, and writes back unchanged; the `meastype` and sleep `state` tables equal the known codes plus `KEPT_UNKNOWN`. The spec has no `required` lists and describes some responses only in prose, so nothing stricter is checked. The spec lives outside the crate and is not packaged (it is Withings' document): in a packaged copy (`Cargo.toml.orig` present, spec absent) `load_spec` returns `None` and each check returns early; in the repository a missing spec fails.

### OAuth2 (`oauth/`)

- `app.rs`: `App` (client ID, `ClientSecret`, redirect URI; endpoints overridable with `with_endpoints`, which returns `Result`) runs authorize / exchange / refresh. Token requests are form posts of `action=requesttoken` to `v2/oauth2` with the secret in the form; the answer is the envelope. Status 601 is `Error::RateLimited`, any other non-zero status `Error::OAuth { status, message }`. `REFRESH_TOKEN_REJECTED` lists the statuses that mean "log in again".
- `state.rs`: the random `state` (`getrandom`, 256 bits, base64url), constant-time compare, `AuthorizationRequest`. `redirect.rs`: `parse_redirect`: checks `state` first (error redirects included, RFC 6749 §10.12; a forged `?error=` is `StateMismatch`), then turns an `error` parameter into `Error::AuthorizationFailed`, and accepts a full URL, `/path?query`, `?query`, the bare query, and a paste that lost `code=` (`<code>&state=...`, which a real login needed): only a first item with no `=` in the raw query, and only when there is no `code` parameter. A repeated-parameter error names the key only if it is in `NAMED_PARAMETERS` (any other key may be the code); no error contains the code.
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

### Stability policy (a promise to users; see "Stability" in `lib.rs` and the crate README)

- Full semver for the crate's own API: `Client`, `ClientBuilder`, the request
  builders, `Pages`, `PerDay`, `Raw`, `DayRange`, `Error` and the types it
  carries, `TokenSource`, `OffsetDateTime`, `oauth`. `Display` texts are not API.
- The one exception: the response models (`models`) are corrected in a minor
  release, even when a field's type changes, when Withings' API changes or real
  data shows a model disagrees with it. List such changes in the CHANGELOG
  under a `### Model corrections` heading, never under another one. New fields
  and variants are additive (`#[non_exhaustive]`, `Unknown`).
- Keep the "What has been checked" sections (`lib.rs`, crate README) true:
  `Activity`, `SleepSummary` and `Workout` are unverified against real
  responses until a real-data run says otherwise.
- The CI job `semver` runs `cargo semver-checks` of `withings` against its
  newest crates.io release, as oura-rs does. When it fails, the change breaks
  the API for semver: while 0.x, it ships only in the next minor version
  (0.1.x -> 0.2.0), never in a patch, and the CHANGELOG lists it (a model
  change under `### Model corrections`). Bump the version; do not weaken or
  skip the check.

## CLI architecture (`crates/withings-cli/src/`)

`main.rs` only gathers the outside world (arguments, environment snapshot, today and the system time zone, whether stdout is a terminal, the standard streams) into `run::Context` / `run::Io` and maps the result to an exit code. Everything else takes those as arguments, so it is testable without the clock or the real home directory.

- `cli.rs`: clap definitions. The help texts are user documentation (`after_help` sections for configuration, output, days and exit status). `parse_date` accepts exactly `YYYY-MM-DD`. `-f/--format` is global and an `Option`: unset means JSON Lines, except for `raw`, which then prints one document. `auth` is a visible alias of `login`.
- `run.rs`: dispatches a command: plan first (usage errors before any I/O), then load the configuration and build the client.
- `plan.rs`: pure planners. `Days::resolve` checks the order of the ends as the library will fill them (`DayRange::days`: `--until` today, `--since` so that the range holds `DEFAULT_SPAN_DAYS` = 7 days, as ouraring), refuses `--since` after `--until` (exit 2) and returns the range with its open ends still open; `measure` keeps open ends open (no days means the whole history). `plan_daily` builds the form of `activity` / `sleep` / `workouts` with the library's `DayRange::ymd_params` (only `lastupdate` when it is given without days), then `data_fields`. `plan_raw` parses `key=value` and trims slashes around the service.
- `data.rs`: fetch and print. The rows are produced by functions shared with `sync` (`measure_rows`, `sleep_days` + `sleep_rows`, `intraday_days` + `intraday_rows`, `list_pages`), so `sync`'s files cannot drift from the commands' output. `measure` (typed `Client::measures`, then `to_records`), `sleep_detail` (typed `sleep_segments`, all days, then `dedup_segments` and `to_local_row`), `intraday` (typed, printed day by day) and `list` (`activity`, `sleep`, `workouts` through `Raw::list`, so items print exactly as received and a field the typed models guessed wrong cannot fail the command). `raw` goes through `Raw::call`.
- `output.rs`: `json_line` is the one place a JSON Lines line is formatted (compact, keys in the order received; `jsonl_bytes` gives `sync` the bytes `-f jsonl` prints). `Printer` writes JSON Lines as items come and flushes at the end of each page or day (`end_batch`); `json` (one pretty array) and `table` are written by `finish`. `table` / `flatten` / `cell` are the old CLI's, unchanged. A closed pipe (`BrokenPipe`) is `Flow::Closed`: output stops quietly with exit 0.
- `config.rs`: `Env` snapshot, config directory (`$XDG_CONFIG_HOME/withings`, else `~/.config/withings`), the `client.env` parser (a malformed line is an error naming the line number, never its content), credential resolution (environment wins), the permission warning, the secret redacted in `Debug`. Only `load` touches the disk. `WITHINGS_API_BASE_URL`, `WITHINGS_AUTHORIZE_URL`, `WITHINGS_TOKEN_URL`, `WITHINGS_NO_BROWSER` and `WITHINGS_NOW` (pins the clock) exist for the integration tests and are read from the environment only.
- `connect.rs`: builds `App` (with endpoint overrides) and `Client` (`RefreshingTokenSource` over `FileTokenStore`, refreshing 5 minutes before expiry as the old CLI did).
- `login.rs`: `login` (loopback listener or `--manual` paste; `parse_redirect` checks `state` and accepts a partial paste, then the code is exchanged at once and the tokens saved; a malformed redirect exits 1, not 2, since it is input rather than an argument; default scopes `user.info,user.metrics,user.activity`; no PKCE, Withings documents none) and `logout` (deletes `tokens.json` and its `.lock`; Withings' revoke needs a signed request the library does not make).
- `callback.rs`: the redirect listener, ported from ouraring: binds `127.0.0.1` before the URL is shown, a hand-written request-line parser (bounded to 8 KiB, 10 s per connection), 404 for other paths, 405 / 431, overall timeout.
- `error.rs`: `CliError`: `Usage` and the library's `InvalidArgument` exit 2, everything else 1; `ReauthRequired` / `Unauthorized` point to `withings login`, `RateLimited` explains the 10-minute polling limit and `--lastupdate`, `OAuth` suggests `withings login --manual` if it persists.
- `sync/`: `withings sync --out DIR`, ported from `ouraring sync` (oura-rs `crates/ouraring-cli/src/sync/`).
  - `plan.rs` (pure): `Part` (`measurements`, `sleep`, `intraday`, `activity`, `workouts`, synced in that order), `select` for `--only`, `check_options` (`--since` not after today, `--days` 1..=`MAX_DAYS`), and `plan` from the stored state (`Missing`, `Empty`, `Newest(day)`; read for `activity` / `workouts` only): measurements `Everything`; sleep and intraday the last `--days` (`DEFAULT_DAYS` 3) through today, `--since` only earlier; activity and workouts from `--since` on a first run, later from `COLLECTION_OVERLAP_DAYS` (7) before the newest stored `date`, `--since` only earlier. A first run without `--since` fails that part; when every selected part is one, the whole command is a usage error.
  - `merge.rs` (pure): strict parsing of `activity.jsonl` (needs a `date`) and `workouts.jsonl` (needs an integer `id`, no repeats): a bad line is an error with its line number, never dropped, and never quotes the line. Workouts merge by `id`, sorted by (`date`, `startdate`, `id`). Activity has no key (several devices per day): inside the requested days the response replaces every stored line, other days stay, fetched items outside the requested days are left out (they would be re-added every run); stable sort by `date`. Fetched lines are `output::json_line` (keys as received, unlike ouraring's sorted keys); stored lines stay byte for byte.
  - `store.rs`: `.withings-sync.lock` (`try_lock`), leftover `.<name>.<pid>.tmp` cleanup in the root, `sleep/` and `intraday/`, atomic write (temp 0600, fsync, rename, fsync dir), `replace_if_changed` (no rewrite of unchanged bytes). New directories 0700; an existing directory is never chmod'ed (the directory `withings-pull` filled is 0775 and read by another program), but a replaced file gets the temp file's 0600.
  - `mod.rs`: the run: state and plan first, then one part at a time. `measurements` = `data::measure_rows` of `plan_measure(all, category all)` through `output::jsonl_bytes`, an empty history fails the part. `sleep` / `intraday` go through `PerDay::next_day` and `data::sleep_rows` / `intraday_rows` per day, writing each day as it arrives; a day without rows writes nothing. `activity` is fetched in windows of `ACTIVITY_CHUNK_DAYS` (180) from `plan::chunks`, all before one merge (a failing window writes nothing); `workouts` in one range; both through `plan_daily` + `data::list_pages`. A failure is reported and the next part runs, except `RateLimited` / `ReauthRequired` / `Unauthorized`, which stop the run.

Output contract: data only on stdout, everything else on stderr as `withings: <what happened>; <what to do>`. Never print tokens, the client secret or the authorization code; the integration tests assert this on every run.

**Compatibility.** A `withings-pull` timer reads `measure --all --category all -f jsonl`, `sleep-detail --since D --until D -f jsonl` and `intraday --since D --until D -f jsonl` into files other tools consume, so their bytes must not change; `withings sync` writes the same files from the same code (`tests/sync.rs` compares them with the goldens and with the commands' stdout). `tests/golden/` holds the old (pre-library) CLI's output for fake bodies, generated by the old code (see its README; never regenerate them from the new code), and `tests/golden.rs` serves each body for exactly the form the old CLI sent and compares stdout in every format. This depends on serde_json's `preserve_order` in the CLI's `Cargo.toml`. An old `tokens.json` (Unix `expires_at`) is read by the library and rewritten at the next refresh.

`tests/cli.rs` and `tests/sync.rs` run the built binary (`CARGO_BIN_EXE_withings`) with a cleared environment, `XDG_CONFIG_HOME` / `HOME` in a tempdir, `TZ=Asia/Tokyo`, `WITHINGS_NOW` pinned and every URL pointed at wiremock; `tests/common` bounds every run with a timeout, matches request forms exactly (`FormIs`), and checks every run's output for secrets.

## CLI conventions shared with ouraring-cli

`withings-cli` (binary `withings`, repository withings-cli) and `ouraring-cli`
(binary `ouraring`, repository oura-rs) follow one contract, so that scripts,
timers and agents can treat them alike. The same text is kept in both
repositories' CLAUDE.md; change it in both. `<bin>` is `withings` or
`ouraring`, `<BIN>` is `WITHINGS` or `OURARING`.

- **Commands.** `login` and `logout` manage the login; `raw` calls any API path
  or action with `key=value` parameters and prints the response as one JSON
  document (pretty when stdout is a terminal, compact otherwise).
- **Days.** `--since` and `--until` take a day written exactly `YYYY-MM-DD`
  (anything else is a usage error). Unless a command is listed below as
  different, they are days in the local time zone, both included, `--until`
  defaults to today and `--since` to 6 days before `--until`: the default is
  the last 7 days, today included. `--since` after `--until` is a usage
  error.
- **Output.** Data, and only data, goes to stdout; listings default to JSON
  Lines (one compact JSON object per line, flushed per page or batch).
  Everything else goes to stderr: errors and warnings as
  `<bin>: <what happened>; <what to do>` (warnings as `<bin>: warning: ...`),
  and prompts and progress messages.
- **Exit status.** 0 on success, 1 on any failure, 2 on invalid arguments
  (clap's own errors and the CLI's usage errors alike), decided before any
  request is sent where possible.
- **Closed pipe.** A closed stdout (`<bin> ... | head`) ends output quietly
  with exit status 0.
- **Configuration.** `client.env` (`KEY=value` lines, `#` comments, optional
  quotes; a malformed line is an error naming its line number, never its
  content) and `tokens.json` live in `$XDG_CONFIG_HOME/<bin>` (a relative
  `XDG_CONFIG_HOME` is ignored), else `~/.config/<bin>`. `client.env` holds
  the application's `<SERVICE>_CLIENT_ID`, `<SERVICE>_CLIENT_SECRET` and
  optional `<SERVICE>_REDIRECT_URI`, where `<SERVICE>` is `WITHINGS` or
  `OURA` (not `OURARING`); environment variables of the same names win over
  the file. A `client.env` that other users can read or write gets a
  warning. `tokens.json` is mode 0600, written atomically, with a
  `tokens.json.lock` so processes refresh one at a time; new tokens are
  saved before they are used. `logout` deletes both files.
- **Login.** The default redirect URI is `http://localhost:8765/callback`.
  `login` binds `127.0.0.1` before it shows the URL (a busy port fails at
  once), opens a browser unless `<BIN>_NO_BROWSER` is set to a non-empty
  value, and takes `--port`, `--timeout` (default 300 seconds) and `--scopes`
  (comma-separated; an unknown name is requested as is, with a warning).
  `login --manual` reads the redirect from stdin instead. It also accepts a
  paste that lost the start of the address up to and including `code=`
  (`<code>&state=...`): only a first item without `=` is taken as the code,
  and only when there is no `code` parameter. The redirect's `state` is
  checked before its `error` and `code`, so a forged error redirect is a
  state mismatch (RFC 6749 §10.12).
- **Testing overrides.** `<BIN>_API_BASE_URL`, `<BIN>_AUTHORIZE_URL`,
  `<BIN>_TOKEN_URL` (and any other endpoint URL), `<BIN>_NO_BROWSER` and
  `<BIN>_NOW` (an RFC 3339 instant) exist for the integration tests. They are
  read from the environment only, never from `client.env`.
- **Secrets.** Tokens, the client secret, authorization codes (and PKCE
  verifiers) are never printed, not even in an error message. The
  integration tests check every run's output for the tokens and the client
  secret, and the login tests also for the code (and verifier).
- **Tests.** Integration tests run the built binary (`CARGO_BIN_EXE_<bin>`)
  with a cleared environment, `HOME` / `XDG_CONFIG_HOME` in a temporary
  directory, the clock pinned with `<BIN>_NOW` where the run depends on it,
  every URL pointed at a `wiremock` server, and a timeout on every run. They
  never reach the real API, except `ouraring`'s `#[ignore]`d tests, which
  talk to Oura's sandbox and run only when asked for.

Deliberate differences, each because of the API behind the tool:

- `withings` keeps `-f jsonl|json|table` (default `jsonl`; `ouraring` prints
  JSON Lines only and has no table) and named data commands (`measure`,
  `activity`, `sleep`, `workouts`, `sleep-detail`, `intraday`) instead of
  `list <endpoint>`, because every Withings service takes different parameters.
  `measure` has no default range (no days means the whole history).
- Both have `sync --out DIR [--quiet]`, which keeps a local copy as JSON Lines
  with the same safeguards: files replaced atomically and only when their
  bytes change, a lock file `.<bin>-sync.lock` in `DIR`, a corrupt stored
  line reported by its line number and never dropped, a failing part
  reported while the others sync (exit status 1), and the rate limit or a
  missing or rejected login stopping the run. They differ where the APIs do.
  `ouraring sync` selects `--endpoints`, requires `--since` on a first run
  (a usage error otherwise), then resumes each endpoint from what is stored,
  writes keys sorted, and files time series by UTC day. `withings sync`
  selects `--only` parts, writes keys in the order received, refetches the
  whole measure history and the last `--days` (default 3) local days of
  `sleep` and `intraday` on every run (the same bytes as `measure`,
  `sleep-detail` and `intraday` print), asks for `activity` 180 days per
  request, and needs `--since` only for the first run of `activity` and
  `workouts`: that part fails while the others sync, and the command exits 2
  only when every selected part needs it. The hidden `ouraring verify`
  requires `--since`.
- `withings` has no PKCE and no revoke: Withings documents no PKCE, and its
  revoke call needs a signed request. `withings logout` only deletes the local
  files; `ouraring logout` revokes at Oura first.
- `withings login` has the visible alias `auth` (the command's earlier name).
- `withings` needs `--manual` in practice: Withings refuses `localhost`
  callback URLs, so the redirect URI is a public HTTPS page.

## Withings API behavior that shapes the code

- Register apps on **Europe Cloud**; US Cloud requires a contract. Withings rejects a `localhost` callback because its servers fetch the callback URL to check it. In practice this means `withings login --manual` with a public HTTPS redirect. Authorization codes expire after 30 seconds, so the code is exchanged right away.
- Access tokens last 3 hours. The refresh token is **rotated on every refresh**, so the new token must be saved (`RefreshingTokenSource` saves it before using it).
- Rate limit is about one request per user every 10 minutes for polling (status 601). Use `--lastupdate` for incremental fetches.
- Data synced in from Apple Health (HealthKit) does **not** show up in the daily aggregate endpoints (`v2/sleep getsummary`, `v2/measure getactivity`). These return empty for it. The data is available from `v2/sleep get` (per-segment sleep) and `v2/measure getintradayactivity`. Request long `v2/sleep get` ranges one day at a time, because long ranges come back truncated.
- `v2/measure getactivity` answers a very long range differently from a short one (observed 2026-12-06 on a real account): ranges of up to 371 days gave one item per day, but the whole history in one request gave two differing items for most days (7,195 items for 3,714 days), neither equal to the short request's item, and a first page of 400 items with `offset: 200`. `sync` therefore asks at most `ACTIVITY_CHUNK_DAYS` (180) days per request (`sync::plan::chunks`); the `activity` command still sends the range as given (its README recommends at most a year).

## Conventions

- Code, comments, commit messages and PR text are in English. Comment only where
  the "why" is not obvious.
- TDD for anything with logic. Tests are pure: they never touch the real
  network or `~/.config/withings`: the library's tests talk to a local
  `wiremock` server, and the CLI's integration tests run the built binary with
  every URL pointed at one. Put logic in pure functions (they take
  `&str` / `Value` / `DayRange`, and a `today` or `now` argument instead of
  reading the clock; inject a clock as `RefreshingTokenSource::with_clock`
  does) and keep the I/O in `main.rs`, `data.rs` or `Client`.
  Fake tokens, secrets and health data only; never record from a real account.
- Zero warnings: `cargo fmt --all --check`, both `cargo clippy` lines above and
  `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features`
  must pass.
- Never print or log tokens or client secrets; types holding them redact them
  in `Debug`. No error carries response data (see "Errors").
- `reqwest` / `tokio` types must not appear in the library's public API.
- Public response types and enums (and enums' struct variants) are
  `#[non_exhaustive]`. Unknown codes and unknown fields must not break parsing.
- `spec/openapi.yaml` is the source of truth; never edit it by hand.
- The CLI's golden files (`crates/withings-cli/tests/golden/`) are never
  regenerated or edited: a golden test that fails means the code is wrong.
- One branch and one PR per change. Commit messages explain why.
