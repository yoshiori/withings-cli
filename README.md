# withings-cli

A typed Rust client for the [Withings API](https://developer.withings.com/api-reference/),
plus a small command-line tool built on it.

This is an unofficial project and is not affiliated with Withings.

## Status

Both crates are on crates.io as 0.1.0 (`withings sync` is unreleased, coming in 0.2.0). 0.x: the API may change before 1.0. The measure, sleep-stage and
minute-level paths reproduce the output of the earlier single-crate CLI
byte for byte; the activity, sleep-summary and workout models follow
Withings' OpenAPI document and have not been checked against real responses.
See [what has been checked](crates/withings#what-has-been-checked) and the
[stability policy](crates/withings#stability).

## Crates

| Crate | Kind | Description |
|---|---|---|
| [`withings`](crates/withings) | library | Typed async client for the Withings API |
| [`withings-cli`](crates/withings-cli) | binary (`withings`) | Command-line client for the Withings API |

## Command-line tool

```sh
cargo install --path crates/withings-cli   # `cargo install withings-cli` once released
```

Register a Withings application on Europe Cloud with a public HTTPS callback
URL, put its client ID, secret and callback URL in
`~/.config/withings/client.env`, and run `withings login --manual` once;
[`crates/withings-cli`](crates/withings-cli#setup) walks through it. Then:

```sh
withings measure --since 2026-11-01 -f table           # weight
withings measure --all --category all                  # every type, whole history
withings activity                                      # the last 7 days
withings sleep-detail --since 2026-11-16 --fields hr   # sleep stages, Apple Health included
withings intraday --since 2026-11-17 --until 2026-11-17
withings raw v2/sleep getsummary startdateymd=2026-11-01 enddateymd=2026-11-07
withings sync --out ~/withings --since 2026-01-01      # keep a local copy (JSON Lines files)
withings logout                                        # delete tokens.json
```

Data goes to stdout as JSON Lines by default (`-f json` for one array,
`-f table` for columns); everything else goes to stderr. `withings sync`
writes files instead: measurements, sleep, intraday, activity and workouts,
kept up to date from a timer (see
[`crates/withings-cli`](crates/withings-cli#sync)). Exit status is 0
on success, 1 on failure and 2 on invalid arguments. See
[`crates/withings-cli`](crates/withings-cli) and `withings --help` for every
option.

## Library usage

See [`crates/withings`](crates/withings) and the API documentation
(`cargo doc -p withings --open`). Requests need a Tokio 1.x runtime with IO
and time enabled.

```rust,no_run
use withings::DayRange;
use withings::jiff::{civil::date, tz::TimeZone};
use withings::models::MeasureType;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = withings::Client::builder()
        .access_token("my-oauth-access-token")
        .user_agent("my-app/1.0")
        .build()?;
    let tz = TimeZone::UTC;
    let november = DayRange::new(Some(date(2026, 11, 1)), Some(date(2026, 11, 30)));

    let mut groups = client.measures().days(november).types([MeasureType::Weight]).list(&tz);
    while let Some(group) = groups.next().await? {
        for measure in &group.measures {
            println!("{} {}: {}", group.date, measure.r#type, measure.scaled());
        }
    }

    // Any other call, with its body as JSON.
    let body = client
        .raw()
        .call("v2/sleep", "getsummary", &[("startdateymd", "2026-11-01"), ("enddateymd", "2026-11-07")])
        .await?;
    println!("{body}");
    Ok(())
}
```

Real data needs an OAuth2 login: `withings::oauth` builds the authorize URL,
checks the redirect, exchanges the code, stores the tokens in a file (mode
0600) and refreshes them. Withings rotates the refresh token on every
refresh, so new tokens are always saved before they are used, and processes
sharing a token file refresh one at a time.

## Building and testing

```sh
cargo build --workspace
cargo test --workspace --all-features
```

Tests never call the Withings API: the library's run against a local mock
server, and the CLI's run the built binary against one.
`spec/openapi.yaml` is Withings' OpenAPI document (see `spec/README.md`); it
is used by the tests in this repository and is not shipped in the packages.

## Minimum supported Rust version

The MSRV is Rust 1.89. It is checked in CI. The MSRV may be raised in a minor release.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
