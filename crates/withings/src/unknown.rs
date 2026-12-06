use std::fmt;

/// A string value this version of the crate does not know, as held by the
/// `Unknown` variant of every string enum (such as
/// [`oauth::Scope`](crate::oauth::Scope)).
///
/// It can only be obtained by parsing (`From<&str>` or `FromStr`), and
/// parsing never puts a known value here, so an `Unknown` never equals a named
/// variant in disguise. Read the value with [`as_str`](Self::as_str).
///
/// A value that is `Unknown` today may become a named variant in a minor
/// release. Code that must keep working across such a release compares
/// [`as_str`](Self::as_str) of the enum instead of matching on the
/// value inside `Unknown`.
///
/// ```
/// use withings::oauth::Scope;
///
/// match Scope::from("user.newthing") {
///     Scope::Unknown(value) => assert_eq!(value.as_str(), "user.newthing"),
///     other => panic!("{other:?} is not unknown"),
/// }
/// ```
///
/// There is no public constructor, so an `Unknown` cannot be built by hand:
///
/// ```compile_fail
/// use withings::oauth::Scope;
///
/// let fake = Scope::Unknown("user.info".into());
/// ```
///
/// ```compile_fail
/// let fake = withings::UnknownValue("user.info".to_owned());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownValue(String);

impl UnknownValue {
    /// Only parsing creates one; callers make sure `value` is not known.
    pub(crate) fn new(value: &str) -> Self {
        Self(value.to_owned())
    }

    /// The value as Withings sent it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for UnknownValue {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UnknownValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A numeric code this version of the crate does not know, as held by the
/// `Unknown` variant of every numeric enum (such as
/// [`MeasureType`](crate::models::MeasureType)).
///
/// It can only be obtained by parsing, and parsing never puts a known code
/// here, so an `Unknown` never equals a named variant in disguise. Read the
/// code with [`id`](Self::id).
///
/// A code that is `Unknown` today may become a named variant in a minor
/// release. Code that must keep working across such a release compares the
/// enum's `id()` instead of matching on the value inside `Unknown`.
///
/// ```
/// use withings::models::MeasureType;
///
/// match MeasureType::from_id(999) {
///     MeasureType::Unknown(code) => assert_eq!(code.id(), 999),
///     other => panic!("{other:?} is not unknown"),
/// }
/// ```
///
/// There is no public constructor:
///
/// ```compile_fail
/// let fake = withings::UnknownId(1);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnknownId(i64);

impl UnknownId {
    /// Only parsing creates one; callers make sure `id` is not known.
    pub(crate) fn new(id: i64) -> Self {
        Self(id)
    }

    /// The code as Withings sent it.
    pub fn id(&self) -> i64 {
        self.0
    }
}

impl fmt::Display for UnknownId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
