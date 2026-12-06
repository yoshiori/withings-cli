# withings

Typed async Rust client for the [Withings API](https://developer.withings.com/api-reference/).

This is an unofficial project and is not affiliated with Withings.

**Status:** under construction and not yet published. The core is in place:
the client, the request pipeline, errors, paging, and the OAuth2 login with
token storage and refresh. Typed endpoints and response models are not;
until they arrive, `Client::raw()` calls any service and returns its body as
`serde_json::Value`. The `withings` command-line tool lives in the
[`withings-cli`](https://github.com/yoshiori/withings-cli) crate.

## Example

```rust,no_run
#[tokio::main]
async fn main() -> withings::Result<()> {
    let client = withings::Client::builder()
        .access_token("my-oauth-access-token")
        .user_agent("my-app/1.0")
        .build()?;
    // Every Withings call is a form POST of an action to a service.
    let body = client
        .raw()
        .call("measure", "getmeas", &[("meastypes", "1"), ("category", "1")])
        .await?;
    println!("{body}");
    Ok(())
}
```

For a login that lasts, run the OAuth2 flow once (`oauth::App`) and let
`oauth::RefreshingTokenSource` refresh the tokens; see the `oauth` module
documentation.

## Features

- Errors that say what to do. Withings answers HTTP 200 with a `status` in
  the body; status 401 gives the token source one chance to renew the token,
  and status 601 (rate limited) is returned at once instead of retried.
- Lazy paging over Withings' `more` / `offset`, with a cap so a runaway
  answer cannot loop forever.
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
