//! Typed async client for the [Withings API](https://developer.withings.com/api-reference/).
//!
//! This is an unofficial project and is not affiliated with Withings.

mod auth;
mod client;
mod decode_reason;
mod error;
mod http;
pub mod oauth;
mod pages;
mod raw;
mod unknown;

pub use auth::{AccessToken, ClientSecret, StaticToken, TokenSource};
pub use client::{Client, ClientBuilder};
pub use decode_reason::{DecodeReason, JsonKind};
pub use error::{Error, ReauthReason, Result};
pub use pages::{Page, Pages};
pub use raw::Raw;
pub use unknown::UnknownValue;
