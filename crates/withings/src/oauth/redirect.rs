use std::collections::HashMap;

use super::state::constant_time_eq;
use crate::{Error, Result};

/// Only parses the query of a bare `code=..&state=..` string.
const PLACEHOLDER_BASE: &str = "http://localhost/";

/// Extracts the authorization `code` from the redirect that ends a login.
///
/// `redirect` may be the full redirect URL, a path with its query (what a
/// local listener sees, `/callback?code=..&state=..`), the query
/// (`?code=..&state=..`), the query without `?`, or a partial copy that
/// lost the `code=` key (`<code>&state=..`): copying from the address bar
/// often loses the start of the URL. Values are percent-decoded. This
/// function is pure: it sends nothing.
///
/// # Errors
///
/// Checked in this order:
///
/// 1. An empty `expected_state`, input that cannot be parsed, or a repeated
///    parameter is [`Error::InvalidArgument`].
/// 2. A `state` that differs from `expected_state` (compared in constant
///    time), or no `state` at all, is [`Error::StateMismatch`]: the redirect
///    may be forged, and its code must not be used. This applies to error
///    redirects too (RFC 6749 §10.12), so a forged `?error=access_denied`
///    is a state mismatch, not the user declining.
/// 3. An `error` parameter (for example `access_denied` when the user
///    declined) becomes [`Error::AuthorizationFailed`] with the
///    `error_description`, if any.
/// 4. A missing or empty `code` is [`Error::InvalidArgument`].
///
/// ```
/// use withings::oauth::parse_redirect;
///
/// let code = parse_redirect("https://example.com/cb?code=abc&state=s1", "s1")?;
/// assert_eq!(code, "abc");
/// assert_eq!(parse_redirect("abc&state=s1", "s1")?, "abc");
/// # Ok::<(), withings::Error>(())
/// ```
pub fn parse_redirect(redirect: &str, expected_state: &str) -> Result<String> {
    if expected_state.is_empty() {
        return Err(Error::invalid_argument(
            "the expected OAuth state is empty; pass AuthorizationRequest::state of this login",
        ));
    }
    let pairs = query_pairs(redirect.trim())?;
    let params = unique(&pairs)?;
    // The state comes first, error redirects included (RFC 6749 §10.12):
    // otherwise anyone could end a login with a forged `?error=...`.
    let state_matches = params
        .get("state")
        .is_some_and(|state| constant_time_eq(state.as_bytes(), expected_state.as_bytes()));
    if !state_matches {
        return Err(Error::StateMismatch {});
    }
    if let Some(error) = params.get("error") {
        return Err(Error::AuthorizationFailed {
            error: (*error).to_owned(),
            description: params.get("error_description").map(|d| (*d).to_owned()),
        });
    }
    let code = match params.get("code") {
        Some(code) => Some(*code),
        // A bare first item (`<code>&state=...`) is the code without its key.
        None => pairs
            .first()
            .filter(|(key, value)| value.is_empty() && !key.is_empty())
            .map(|(key, _)| key.as_str()),
    };
    match code {
        Some(code) if !code.is_empty() => Ok(code.to_owned()),
        _ => Err(Error::invalid_argument(
            "the redirect has no `code` parameter; paste the whole URL the browser was sent \
             to after approving access",
        )),
    }
}

/// The query's parameters in order, percent-decoded.
fn query_pairs(redirect: &str) -> Result<Vec<(String, String)>> {
    let unparseable = || {
        Error::invalid_argument(
            "the redirect is neither a URL nor a query string; paste the whole URL the browser \
             was sent to after approving access",
        )
    };
    let query = if redirect.contains("://") {
        reqwest::Url::parse(redirect)
            .map_err(|_| unparseable())?
            .query()
            .unwrap_or_default()
            .to_owned()
    } else {
        let query = redirect
            .split_once('?')
            .map_or(redirect, |(_, query)| query);
        query.split('#').next().unwrap_or_default().to_owned()
    };
    let url =
        reqwest::Url::parse(&format!("{PLACEHOLDER_BASE}?{query}")).map_err(|_| unparseable())?;
    Ok(url.query_pairs().into_owned().collect())
}

fn unique(pairs: &[(String, String)]) -> Result<HashMap<&str, &str>> {
    let mut params = HashMap::new();
    for (key, value) in pairs {
        if params.insert(key.as_str(), value.as_str()).is_some() {
            return Err(Error::invalid_argument(format!(
                "the redirect repeats the `{key}` parameter; paste the URL exactly as the browser \
                 shows it"
            )));
        }
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE: &str = "expected-state";

    #[test]
    fn accepts_full_url_path_query_and_bare_query() {
        for input in [
            "http://localhost:8765/callback?code=abc&state=expected-state",
            "https://example.com/cb?state=expected-state&code=abc#fragment",
            "/callback?state=expected-state&code=abc",
            "?code=abc&state=expected-state",
            "code=abc&state=expected-state",
            "  code=abc&state=expected-state\n",
            "code=abc&state=expected-state#fragment",
        ] {
            assert_eq!(parse_redirect(input, STATE).unwrap(), "abc", "{input}");
        }
    }

    #[test]
    fn accepts_a_copy_that_lost_the_code_key() {
        // What a user really pasted: the address bar copy started inside
        // the query.
        assert_eq!(
            parse_redirect("abc&state=expected-state\n", STATE).unwrap(),
            "abc"
        );
        assert_eq!(
            parse_redirect("abc&state=expected-state", STATE).unwrap(),
            "abc"
        );
    }

    #[test]
    fn values_are_percent_decoded() {
        let code = parse_redirect("code=a%2Fb%2Bc+d&state=expected%2Dstate", STATE).unwrap();
        assert_eq!(code, "a/b+c d");
    }

    #[test]
    fn missing_or_empty_code_is_an_invalid_argument() {
        for input in [
            "state=expected-state",
            "code=&state=expected-state",
            "&state=expected-state",
        ] {
            let err = parse_redirect(input, STATE).unwrap_err();
            assert!(
                matches!(err, Error::InvalidArgument { .. }),
                "{input}: {err:?}"
            );
            assert!(err.to_string().contains("code"), "{err}");
        }
    }

    #[test]
    fn wrong_or_missing_state_is_a_state_mismatch() {
        for input in [
            "code=abc&state=other",
            "code=abc&state=expected-stat",
            "code=abc&state=",
            "code=abc",
            "abc",
            "/callback?code=abc&state=other",
        ] {
            let err = parse_redirect(input, STATE).unwrap_err();
            assert!(
                matches!(err, Error::StateMismatch { .. }),
                "{input}: {err:?}"
            );
        }
    }

    #[test]
    fn error_redirect_becomes_an_authorization_failure() {
        let err = parse_redirect(
            "http://localhost/cb?error=access_denied&error_description=User+denied+access&state=expected-state",
            STATE,
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::AuthorizationFailed { error, description }
                if error == "access_denied" && description.as_deref() == Some("User denied access")),
            "{err:?}"
        );
        assert!(err.to_string().contains("access_denied"), "{err}");
        let err = parse_redirect("/callback?error=access_denied&state=expected-state", STATE)
            .unwrap_err();
        assert!(
            matches!(&err, Error::AuthorizationFailed { error, description: None } if error == "access_denied"),
            "{err:?}"
        );
    }

    /// RFC 6749 §10.12: `state` protects error redirects too, so a forged
    /// `?error=access_denied` must not be reported as the user declining.
    #[test]
    fn an_error_redirect_with_a_wrong_or_missing_state_is_a_state_mismatch() {
        for input in [
            "error=access_denied",
            "error=access_denied&error_description=User+denied+access",
            "error=access_denied&state=other",
            "error=server_error&state=",
            "http://localhost/cb?error=access_denied&state=expected-stat",
        ] {
            let err = parse_redirect(input, STATE).unwrap_err();
            assert!(
                matches!(err, Error::StateMismatch { .. }),
                "{input}: {err:?}"
            );
        }
    }

    #[test]
    fn repeated_parameters_are_rejected() {
        let err = parse_redirect("code=a&code=b&state=expected-state", STATE).unwrap_err();
        assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
    }

    #[test]
    fn unparseable_input_and_empty_expected_state_are_rejected() {
        let err = parse_redirect("http://[::1", STATE).unwrap_err();
        assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
        let err = parse_redirect("code=abc&state=", "").unwrap_err();
        assert!(matches!(err, Error::InvalidArgument { .. }), "{err:?}");
    }

    #[test]
    fn errors_do_not_echo_the_code() {
        for input in [
            "code=secret-code-123&state=wrong",
            "secret-code-123&state=wrong",
        ] {
            let err = parse_redirect(input, STATE).unwrap_err();
            assert!(!err.to_string().contains("secret-code-123"));
            assert!(!format!("{err:?}").contains("secret-code-123"));
        }
    }
}
