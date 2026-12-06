# withings-cli

A small command-line client for the [Withings API](https://developer.withings.com/):
body measurements (weight, body fat, blood pressure, ...), daily activity,
sleep summaries, workouts, and any other call through `withings raw`. It is
built on the `withings` library in `crates/withings`.

Output is JSON Lines by default (one compact JSON object per line; `-f json`
for one array, `-f table` for columns), so it composes with `jq`, cron jobs
and agents.

This is an unofficial project and is not affiliated with Withings.

## Setup

1. Create an application on the [Withings developer dashboard](https://developer.withings.com/dashboard/)
   (choose **Europe Cloud**: the Public API, no contract needed; US Cloud is
   contract-only). Withings checks that the callback URL is reachable from
   its servers, so `localhost` is rejected. Register any public HTTPS page you
   control, e.g. your GitHub Pages site:

   ```
   https://<you>.github.io/
   ```

   The page is never read by this tool; after consent the browser just lands
   there with `?code=...&state=...` in the address bar.

2. Put its credentials in `~/.config/withings/client.env` (or
   `$XDG_CONFIG_HOME/withings/client.env`) and `chmod 600` it:

   ```sh
   WITHINGS_CLIENT_ID=...
   WITHINGS_CLIENT_SECRET=...
   WITHINGS_REDIRECT_URI=https://<you>.github.io/   # the callback URL you registered
   ```

   The file holds `KEY=value` lines, `#` comments and optionally quoted
   values; a line that is none of these is an error naming its line number.
   Environment variables with the same names take precedence. Commands warn
   if other users can read the file.

3. Build and log in once:

   ```sh
   cargo install --path crates/withings-cli   # installs ~/.cargo/bin/withings
   withings login --manual                    # prints a URL; open it, allow access, paste the URL you land on
   ```

   Paste within 30 seconds: that is how long the authorization code lives. A
   partial copy that still holds the code and `state` (such as
   `<code>&state=...`) is accepted. `withings auth` is an alias of
   `withings login`. Without `--manual`, `login` listens on `127.0.0.1` at
   the redirect URI's port and receives the redirect itself, which only works
   for an `http://localhost` or `http://127.0.0.1` redirect URI (for example
   behind your own reachable proxy); `--port` and `--timeout` (default 300
   seconds) adjust it, and it opens the browser unless
   `WITHINGS_NO_BROWSER=1` is set.

Tokens are stored in `tokens.json` next to `client.env` (mode 600) and
refreshed automatically, five minutes before they expire. Access tokens last
3 hours; the refresh token is rotated on every refresh and saved before it is
used. A `tokens.json` written by earlier versions keeps working.

`withings logout` deletes `tokens.json` and its `.lock` file. It does not
revoke the login at Withings (that call needs a signed request); remove the
application's access in your Withings account settings for that.

## Usage

```sh
withings measure                                   # weight, all history
withings measure --types weight,fat_ratio,muscle_mass --since 2026-10-01 -f table
withings measure --all --lastupdate 1794870000     # every type, changed since a Unix time
withings activity --since 2026-11-01 -f table      # steps, distance, calories per day
withings sleep --since 2026-11-01
withings workouts --since 2026-11-01
withings sleep-detail --since 2026-11-16 --fields hr  # sleep stages, incl. Apple Health
withings intraday --since 2026-11-17 --until 2026-11-17  # minute by minute
withings raw v2/sleep getsummary startdateymd=2026-11-01 data_fields=total_sleep_time
```

- `--since` / `--until` are days written `YYYY-MM-DD` in the local time
  zone, both included. `activity`, `sleep`, `workouts`, `sleep-detail` and
  `intraday` need both ends: a missing `--until` is today and a missing
  `--since` is 6 days before `--until` (7 days). `measure` sends only the days given,
  so without them it returns the whole history.
- `measure` returns one object per measure group with named values, e.g.
  `{"date":"2026-11-17T08:00:00+09:00","grpid":1,"category":"real","fat_ratio":18.5,"weight":68.45}`.
  Names follow the meastype table in the [OpenAPI spec](https://developer.withings.com/openapi.yaml)
  (weight, fat_ratio, fat_mass, muscle_mass, bone_mass, hydration,
  visceral_fat, bmr, metabolic_age, heart_pulse, ...). Unlisted types appear
  as `type_<id>`; `--types` also accepts ids. `--category` is `real`
  (default), `goal` or `all`.
- `activity`, `sleep` and `workouts` print the API's items exactly as
  received, following pages. `--fields` sets `data_fields`; `--lastupdate`
  alone sends no dates.
- Data synced from Apple Health (HealthKit) is missing from the daily
  summaries behind `activity` and `sleep`. Use `sleep-detail` (one row per
  sleep stage: `start`, `end`, `state` = awake/light/deep/rem, `model`,
  `model_id`) and `intraday` (one row per timestamp: `time`, `steps`,
  `heart_rate`, `calories`, ...). Both make one request per day. A
  `sleep-detail` day is the night that ends on it, from noon the day before
  to noon. Several sources (e.g. a watch and a ring) can cover the same
  night, so group by `model_id` before adding durations up.
- `raw` prints the `body` of any call to `https://wbsapi.withings.net/<service>`
  as one JSON document (pretty on a terminal, compact otherwise); with `-f`
  it is printed as a single item in that format.
- The API allows about one request per user every 10 minutes for polling;
  use `--lastupdate` for incremental fetches.

### Output and errors

Data goes to stdout only. JSON Lines are written as the data arrives (after
each page or day); `-f json` and `-f table` print once everything is
fetched. A closed pipe (`withings measure | head`) ends the command quietly.
Messages and errors go to stderr as `withings: <what happened>; <what to
do>`. Tokens, the client secret and the authorization code are never
printed.

Exit status: 0 on success, 1 on failure, 2 on invalid arguments (a malformed
date, `--since` after `--until`, an unknown measure type, a `raw` parameter
that is not `key=value`, ...).

## Development

The repository is a Cargo workspace: the library is in `crates/withings` and
the CLI (package `withings-cli`, binary `withings`) in
`crates/withings-cli`. The minimum supported Rust version is 1.89.

```sh
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
