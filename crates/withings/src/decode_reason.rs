//! Why a response did not decode, described without any value from it.
//!
//! serde's messages quote the value that failed (`invalid type: string
//! "…", expected i64`), and in a Withings response that value is health data.
//! So the message is only read, never kept: its fixed words are mapped onto
//! the closed types below, and anything unrecognised becomes a variant with
//! no payload.

use std::fmt;

/// The JSON type of a value, as far as a decoding error reveals it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum JsonKind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean,
    /// A number without a fractional part, or an integer type in the model.
    Integer,
    /// A number with a fractional part, or a floating-point type in the model.
    Number,
    /// A string.
    String,
    /// An array.
    Array,
    /// An object.
    Object,
    /// Something else, or a type the error does not name.
    Other,
}

impl JsonKind {
    /// Reads serde's fixed word for the value found, such as `string` in
    /// `string "…"`. Only the leading word decides; the value after it is
    /// never looked at.
    fn from_found(found: &str) -> Self {
        const PREFIXES: &[(&str, JsonKind)] = &[
            ("null", JsonKind::Null),
            ("boolean ", JsonKind::Boolean),
            ("integer ", JsonKind::Integer),
            ("floating point ", JsonKind::Number),
            ("number", JsonKind::Number),
            ("string ", JsonKind::String),
            ("character ", JsonKind::String),
            ("sequence", JsonKind::Array),
            ("map", JsonKind::Object),
        ];
        PREFIXES
            .iter()
            .find(|(prefix, _)| found.starts_with(prefix))
            .map_or(Self::Other, |(_, kind)| *kind)
    }

    /// Reads what the model expected from the end of serde's message. That
    /// text comes from this crate's types, not from the response.
    fn from_expected(expected: &str) -> Self {
        match expected {
            "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" => Self::Integer,
            "f32" | "f64" => Self::Number,
            "a string" => Self::String,
            "a boolean" => Self::Boolean,
            "a sequence" => Self::Array,
            "a map" => Self::Object,
            e if e.starts_with("struct ") => Self::Object,
            e if e.ends_with(" string") => Self::String,
            _ => Self::Other,
        }
    }

    fn with_article(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Boolean => "a boolean",
            Self::Integer => "an integer",
            Self::Number => "a number",
            Self::String => "a string",
            Self::Array => "an array",
            Self::Object => "an object",
            Self::Other => "a value of another type",
        }
    }
}

impl fmt::Display for JsonKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.with_article())
    }
}

/// Why a successful response did not match the expected type, as carried by
/// [`Error::Decode`](crate::Error::Decode).
///
/// It holds no text or number from the response: every variant is built
/// from serde's fixed wording through a closed mapping.
///
/// The enum and its struct variants are `#[non_exhaustive]`: match them
/// with `..`, so that variants and fields can be added in a minor release.
///
/// ```
/// use withings::{DecodeReason, JsonKind};
///
/// fn is_null_for_required(reason: &DecodeReason) -> bool {
///     matches!(reason, DecodeReason::InvalidType { found: JsonKind::Null, .. })
/// }
/// # let _ = is_null_for_required;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DecodeReason {
    /// A field the model requires is absent; the error's `path` ends with
    /// its name (taken from the model, not the response).
    MissingField,
    /// The value has a different JSON type than the model expects, such as a
    /// string where an integer belongs, or `null` where a value is required.
    #[non_exhaustive]
    InvalidType {
        /// What the model expects.
        expected: JsonKind,
        /// What the response has.
        found: JsonKind,
    },
    /// The value has the right JSON type but is out of range or not allowed,
    /// such as a negative number for an unsigned field.
    #[non_exhaustive]
    InvalidValue {
        /// What the model expects.
        expected: JsonKind,
        /// What the response has.
        found: JsonKind,
    },
    /// A string the model parses, such as a date or a date-time, was
    /// rejected.
    Unparseable,
    /// The response is not valid JSON.
    #[non_exhaustive]
    Syntax {
        /// The line of the first invalid character (1-based).
        line: usize,
        /// The column of the first invalid character (1-based).
        column: usize,
    },
    /// The response ended in the middle of a JSON value.
    Truncated,
    /// Any other reason; no detail is kept.
    Other,
}

/// Pins that the struct variants of [`DecodeReason`] are `#[non_exhaustive]`
/// (other crates cannot build them, so fields can be added later):
///
/// ```compile_fail
/// use withings::{DecodeReason, JsonKind};
/// let _ = DecodeReason::InvalidType { expected: JsonKind::Integer, found: JsonKind::String };
/// ```
///
/// ```compile_fail
/// use withings::{DecodeReason, JsonKind};
/// let _ = DecodeReason::InvalidValue { expected: JsonKind::Integer, found: JsonKind::Integer };
/// ```
///
/// ```compile_fail
/// let _ = withings::DecodeReason::Syntax { line: 1, column: 1 };
/// ```
///
/// ```
/// use withings::{DecodeReason, JsonKind};
/// // The same paths compile in a pattern with `..`.
/// fn known(reason: DecodeReason) -> bool {
///     matches!(
///         reason,
///         DecodeReason::InvalidType { expected: JsonKind::Integer, .. }
///             | DecodeReason::InvalidValue { found: JsonKind::Integer, .. }
///             | DecodeReason::Syntax { line: 1, .. }
///     )
/// }
/// # let _ = known;
/// ```
#[cfg(doctest)]
struct NonExhaustiveVariants;

const MISSING_FIELD: &str = "missing field `";
const INVALID_TYPE: &str = "invalid type: ";
const INVALID_VALUE: &str = "invalid value: ";
const EXPECTED: &str = ", expected ";
const POSITION: &str = " at line ";
/// Messages serde produces for reasons other than a parser rejecting a
/// value; they become [`DecodeReason::Other`].
const OTHER_PREFIXES: &[&str] = &[
    "duplicate field `",
    "unknown field `",
    "unknown variant `",
    "invalid length ",
];

impl DecodeReason {
    /// Classifies `error`; `field` receives the name of a missing field.
    ///
    /// The message is read here and dropped: nothing derived from it but
    /// the closed variants (and a field name that passed
    /// [`is_field_name`]) leaves this function.
    pub(crate) fn classify(error: &serde_json::Error) -> (Self, Option<String>) {
        use serde_json::error::Category;
        match error.classify() {
            Category::Syntax => (
                Self::Syntax {
                    line: error.line(),
                    column: error.column(),
                },
                None,
            ),
            Category::Eof => (Self::Truncated, None),
            Category::Io => (Self::Other, None),
            Category::Data => Self::classify_data(&error.to_string()),
        }
    }

    fn classify_data(message: &str) -> (Self, Option<String>) {
        let message = message
            .rfind(POSITION)
            .map_or(message, |end| &message[..end]);
        if let Some(rest) = message.strip_prefix(MISSING_FIELD) {
            let field = rest
                .split('`')
                .next()
                .filter(|name| is_field_name(name))
                .map(str::to_owned);
            return (Self::MissingField, field);
        }
        let mismatch = |rest: &str| {
            let expected = rest.rfind(EXPECTED).map_or(JsonKind::Other, |at| {
                JsonKind::from_expected(&rest[at + EXPECTED.len()..])
            });
            (expected, JsonKind::from_found(rest))
        };
        if let Some(rest) = message.strip_prefix(INVALID_TYPE) {
            let (expected, found) = mismatch(rest);
            return (Self::InvalidType { expected, found }, None);
        }
        if let Some(rest) = message.strip_prefix(INVALID_VALUE) {
            let (expected, found) = mismatch(rest);
            return (Self::InvalidValue { expected, found }, None);
        }
        if OTHER_PREFIXES.iter().any(|p| message.starts_with(p)) {
            return (Self::Other, None);
        }
        // A custom error, such as a date or date-time parser rejecting a
        // string. Its text may quote the input.
        (Self::Unparseable, None)
    }
}

/// Field names come from the models' code; anything else is not kept.
fn is_field_name(name: &str) -> bool {
    const MAX_FIELD_NAME_LEN: usize = 64;
    !name.is_empty()
        && name.len() <= MAX_FIELD_NAME_LEN
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl fmt::Display for DecodeReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField => f.write_str("the field is missing"),
            Self::InvalidType { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            Self::InvalidValue { expected, found } => write!(
                f,
                "expected {expected}, found {found} that is out of range or not allowed"
            ),
            Self::Unparseable => {
                f.write_str("the value could not be parsed (such as a malformed date or time)")
            }
            Self::Syntax { line, column } => write!(
                f,
                "the response is not valid JSON (line {line}, column {column})"
            ),
            Self::Truncated => f.write_str("the response ended in the middle of a value"),
            Self::Other => f.write_str("the value was rejected"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason_of(json: &str) -> (DecodeReason, Option<String>) {
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Model {
            count: i64,
            small: Option<u8>,
            day: Option<jiff::civil::Date>,
            tags: Option<Vec<String>>,
        }
        let error = serde_json::from_str::<Model>(json).unwrap_err();
        DecodeReason::classify(&error)
    }

    #[test]
    fn serde_messages_map_onto_closed_reasons() {
        use DecodeReason::*;
        use JsonKind as K;
        let mismatch = |expected, found| InvalidType { expected, found };
        let cases: &[(&str, DecodeReason)] = &[
            (r#"{"count": "x"}"#, mismatch(K::Integer, K::String)),
            (r#"{"count": 1.5}"#, mismatch(K::Integer, K::Number)),
            (r#"{"count": null}"#, mismatch(K::Integer, K::Null)),
            (r#"{"count": true}"#, mismatch(K::Integer, K::Boolean)),
            (r#"{"count": []}"#, mismatch(K::Integer, K::Array)),
            (r#"{"count": {}}"#, mismatch(K::Integer, K::Object)),
            (r#"{"count": 1, "tags": 7}"#, mismatch(K::Array, K::Integer)),
            (
                r#"{"count": 1, "tags": [7]}"#,
                mismatch(K::String, K::Integer),
            ),
            (
                r#"{"count": 1, "small": 300}"#,
                InvalidValue {
                    expected: K::Integer,
                    found: K::Integer,
                },
            ),
            (r#"{"count": 1, "day": "2026-13-45"}"#, Unparseable),
            (r#"{"count": 1"#, Truncated),
            (
                r#"{"count": 1,,}"#,
                Syntax {
                    line: 1,
                    column: 13,
                },
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(reason_of(json).0, *expected, "{json}");
        }
        assert_eq!(reason_of("{}"), (MissingField, Some("count".to_owned())));
    }

    #[test]
    fn only_field_like_names_are_kept() {
        assert!(is_field_name("timestamp_unix"));
        for bad in ["", "a b", "a`b", "\"x\"", &"a".repeat(65)] {
            assert!(!is_field_name(bad), "{bad:?}");
        }
        let (reason, field) = DecodeReason::classify_data("missing field `not a name`");
        assert_eq!((reason, field), (DecodeReason::MissingField, None));
    }

    #[test]
    fn reasons_read_as_words() {
        let reason = DecodeReason::InvalidType {
            expected: JsonKind::Integer,
            found: JsonKind::String,
        };
        assert_eq!(reason.to_string(), "expected an integer, found a string");
        let reason = DecodeReason::InvalidType {
            expected: JsonKind::Integer,
            found: JsonKind::Null,
        };
        assert_eq!(reason.to_string(), "expected an integer, found null");
    }
}
