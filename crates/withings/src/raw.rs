use std::fmt;

use serde_json::Value;

use crate::{Client, Error, Pages, Result};

/// Prefix of the services of version 2 of the API, such as `v2/measure`.
const V2_PREFIX: &str = "v2/";
/// Parameters the pipeline sets itself, so a caller must not pass them.
const RESERVED_PARAM: &str = "action";
/// The parameter [`Pages`] sets for every page after the first.
const OFFSET_PARAM: &str = "offset";

/// Untyped access to any Withings service, returned by [`Client::raw`].
///
/// A call is `POST {base_url}/{service}` with `action` and the parameters
/// as a form, like every Withings call; the result is the envelope's `body`.
#[derive(Clone)]
pub struct Raw {
    client: Client,
}

impl Raw {
    pub(crate) fn new(client: Client) -> Self {
        Self { client }
    }

    /// Calls `action` of `service` with `params` and returns the response
    /// `body` as JSON.
    ///
    /// `service` is a name such as `measure`, optionally with the `v2/`
    /// prefix (`v2/measure`, `v2/sleep`), made of ASCII letters, digits and
    /// `_`. `action` (such as `getmeas`) is made of the same characters, and
    /// `params` must not contain `action`.
    ///
    /// # Errors
    ///
    /// Any [error of a request](Error#errors-of-a-request) (`Decode` only if
    /// the response is not a JSON envelope), and [`Error::InvalidArgument`],
    /// without sending a request, for arguments that break the rules above.
    ///
    /// ```no_run
    /// # async fn run() -> withings::Result<()> {
    /// let client = withings::Client::builder().access_token("token").build()?;
    /// let body = client
    ///     .raw()
    ///     .call("measure", "getmeas", &[("meastypes", "1"), ("category", "1")])
    ///     .await?;
    /// println!("{body}");
    /// # Ok(()) }
    /// ```
    pub async fn call(
        &self,
        service: &str,
        action: &str,
        params: &[(&str, &str)],
    ) -> Result<Value> {
        validate_call(service, action, params, &[RESERVED_PARAM])?;
        self.client
            .call_json(service, action, &owned_params(params))
            .await
    }

    /// Lists a paginated result, following `more` / `offset`, yielding each
    /// element of the array under `list_key` in the body (such as `measuregrps`
    /// for `measure getmeas`, `activities` for `v2/measure getactivity`).
    ///
    /// The same rules as for [`call`](Self::call) apply; in addition
    /// `params` must not contain `offset`, which the pager sets, and
    /// `list_key` must not be empty. A rule broken is returned by the first
    /// call on the returned [`Pages`].
    pub fn list(
        &self,
        service: &str,
        action: &str,
        params: &[(&str, &str)],
        list_key: &str,
    ) -> Pages<Value> {
        let checked = validate_call(service, action, params, &[RESERVED_PARAM, OFFSET_PARAM])
            .and_then(|()| {
                if list_key.is_empty() {
                    Err(Error::invalid_argument(
                        "the list key is empty; pass the name of the array in the response \
                         body, such as `series` or `activities`",
                    ))
                } else {
                    Ok(())
                }
            });
        match checked {
            Ok(()) => Pages::new(
                self.client.clone(),
                service,
                action,
                owned_params(params),
                list_key,
            ),
            Err(error) => Pages::failed(self.client.clone(), error),
        }
    }
}

impl fmt::Debug for Raw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Raw").finish_non_exhaustive()
    }
}

fn owned_params(params: &[(&str, &str)]) -> Vec<(String, String)> {
    params
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn validate_call(
    service: &str,
    action: &str,
    params: &[(&str, &str)],
    reserved: &[&str],
) -> Result<()> {
    validate_service(service)?;
    if !is_name(action) {
        return Err(Error::invalid_argument(
            "the action must be non-empty and contain only ASCII letters, digits and `_`, \
             such as `getmeas`",
        ));
    }
    if let Some((key, _)) = params.iter().find(|(key, _)| reserved.contains(key)) {
        return Err(Error::invalid_argument(format!(
            "the parameter `{key}` is set by the client; pass the action as its own argument \
             and leave `offset` to the pager"
        )));
    }
    Ok(())
}

/// The service becomes the URL path, so only the shapes Withings uses are
/// allowed (`measure`, `v2/measure`): nothing that could climb out of the
/// base URL (`..`), replace its host or smuggle a query.
pub(crate) fn validate_service(service: &str) -> Result<()> {
    let name = service.strip_prefix(V2_PREFIX).unwrap_or(service);
    if !is_name(name) {
        return Err(Error::invalid_argument(
            "the service must be a name of ASCII letters, digits and `_`, optionally with the \
             `v2/` prefix, such as `measure` or `v2/sleep`; pass parameters separately",
        ));
    }
    Ok(())
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_are_allow_listed() {
        for ok in [
            "measure",
            "v2/measure",
            "v2/sleep",
            "notify",
            "v2/oauth2",
            "a_b",
        ] {
            assert!(validate_service(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "v2/",
            "/measure",
            "measure/",
            "v2/v2/measure",
            "v3/measure",
            "..",
            "v2/..",
            "../measure",
            "../v2/measure",
            "/v2/measure",
            "measure?action=x",
            "measure#x",
            "@evil.example",
            "measure%2F..",
            "v2//measure",
            "mé",
            "measure ",
        ] {
            assert!(validate_service(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn actions_and_reserved_parameters_are_checked() {
        assert!(validate_call("measure", "getmeas", &[("category", "1")], &["action"]).is_ok());
        for action in ["", "get meas", "get&x=1"] {
            assert!(
                validate_call("measure", action, &[], &["action"]).is_err(),
                "{action:?}"
            );
        }
        let err = validate_call("measure", "getmeas", &[("action", "x")], &["action"]).unwrap_err();
        assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
        assert!(err.to_string().contains("`action`"), "{err}");
        assert!(
            validate_call(
                "measure",
                "getmeas",
                &[("offset", "3")],
                &["action", "offset"]
            )
            .is_err()
        );
    }
}
