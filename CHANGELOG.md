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
- `spec/openapi.yaml`: Withings' OpenAPI document, downloaded 2026-12-06.

### Changed

- The repository is a Cargo workspace: the CLI moved to `crates/withings-cli`
  (package `withings-cli`, binary still `withings`) and the library lives in
  `crates/withings`. The CLI's behaviour is unchanged.
- Licence: `MIT OR Apache-2.0` instead of MIT only.
- Minimum supported Rust version: 1.89.
