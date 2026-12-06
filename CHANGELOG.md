# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Neither crate is published on crates.io yet; entries collect here until the
first release.

### Added

- `withings`: a new library crate for a typed async client of the Withings
  API. It is empty for now.

### Changed

- The repository is a Cargo workspace: the CLI moved to `crates/withings-cli`
  (package `withings-cli`, binary still `withings`) and the library lives in
  `crates/withings`. The CLI's behaviour is unchanged.
- Licence: `MIT OR Apache-2.0` instead of MIT only.
- Minimum supported Rust version: 1.89.
