use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::{Error, Result};

/// Random bytes behind each `state`: 256 bits, which base64url-encode to 43
/// characters.
const RANDOM_BYTES: usize = 32;

/// 256 random bits from the operating system, base64url-encoded.
pub(crate) fn random_token() -> Result<String> {
    let mut bytes = [0u8; RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| {
        Error::invalid_config(format!(
            "the operating system's random number generator failed ({e}); an OAuth state \
             cannot be generated safely on this system"
        ))
    })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Compares in time that depends only on the lengths, so that a forged
/// `state` cannot be guessed byte by byte from response timing.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// The start of a login: the URL to send the user to, and the `state` the
/// redirect must carry back.
///
/// Keep [`state`](Self::state) until the user comes back, then pass it to
/// [`parse_redirect`](super::parse_redirect). Withings' authorization codes
/// are valid for 30 seconds, so exchange the code right away.
#[must_use = "send the user to url() and keep the state until the redirect arrives"]
#[derive(Debug, Clone)]
pub struct AuthorizationRequest {
    pub(crate) url: String,
    pub(crate) state: String,
}

impl AuthorizationRequest {
    /// The URL to open in the user's browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The random `state` sent in the URL; the redirect must carry it back.
    pub fn state(&self) -> &str {
        &self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_base64url_with_256_bits() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
    }

    #[test]
    fn constant_time_eq_compares_content_and_length() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(constant_time_eq(b"", b""));
    }
}
