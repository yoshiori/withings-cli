//! Response types and what is computed from them.
//!
//! # Rules every model follows
//!
//! - Fields are named after the JSON keys (`type` is `r#type`). Fields the
//!   spec lists but whose presence depends on the device or the data source
//!   (most measurement values) are not modelled: they stay in `extra()`.
//! - Fields this crate does not know are kept in [`extra()`](SleepSegment::extra),
//!   and numeric codes it does not know parse to an `Unknown(`[`UnknownId`](crate::UnknownId)`)`
//!   variant, so new fields and codes never break parsing.
//! - **`Serialize` writes back what Withings sent**: the same keys, in the
//!   order they arrived, and nothing else. An absent optional field stays
//!   absent (it is not written as `null`); a key that was sent as `null`
//!   is written as `null`. Fields set after parsing come after the keys that
//!   were sent. Numbers in `extra()` keep their form (`1` stays `1`, `1.0`
//!   stays `1.0`).
//! - Objects nested inside `extra()` (such as a sleep segment's `hr`) are
//!   `serde_json` maps: they keep their key order only if serde_json's
//!   `preserve_order` feature is enabled somewhere in the build, as it is in
//!   the `withings` CLI. Without it they are written with sorted keys.
//! - Equality compares the values, not the order the keys arrived in.
//!
//! # Where models are looser or stricter than the spec
//!
//! `spec/openapi.yaml` marks no response property as required, so by the
//! spec every field would be optional. A few are required here because
//! nothing useful can be computed without them and the CLI has always
//! required them: [`MeasureGroup`]'s `grpid`, `date`, `category` and
//! `measures`, [`Measure`]'s `value`, `type` and `unit`, and
//! [`SleepSegment`]'s `startdate` and `enddate`. The places where this crate
//! accepts more than the spec describes are listed on the types:
//! [`SleepSegment`] (the spec calls `series` an object; it is an array), and
//! the numeric enums that keep some documented codes `Unknown`
//! ([`MeasureType`], [`SleepState`]).

mod activity;
mod intraday;
mod measure;
mod sleep_segment;
mod sleep_summary;
pub(crate) mod wire;
mod workout;

pub use activity::Activity;
pub(crate) use intraday::entries_from_body;
pub use intraday::{IntradayEntry, IntradaySample};
pub use measure::{
    Measure, MeasureCategory, MeasureGroup, MeasureRecord, MeasureType, RecordCategory,
    parse_types, scaled, to_records,
};
pub(crate) use sleep_segment::segments_from_body;
pub use sleep_segment::{SleepSegment, SleepState, dedup_segments};
pub use sleep_summary::SleepSummary;
pub use workout::Workout;

use std::fmt;

/// A name that is neither a known name of a numeric enum nor a number, as
/// returned by the `FromStr` of [`MeasureType`], [`MeasureCategory`] and
/// [`SleepState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseNameError {
    kind: &'static str,
    id_name: &'static str,
    name: String,
    known: &'static [(i64, &'static str)],
}

impl ParseNameError {
    /// The name that was not recognised.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for ParseNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known: Vec<&str> = self.known.iter().map(|(_, name)| *name).collect();
        write!(
            f,
            "unknown {} '{}'; use one of {} or a numeric {} id",
            self.kind,
            self.name,
            known.join(", "),
            self.id_name
        )
    }
}

impl std::error::Error for ParseNameError {}

/// Generates a numeric enum: the listed variants, an `Unknown(UnknownId)`
/// variant for codes this crate does not know, `id`, `from_id`, `name`
/// (`<prefix>_<id>` for an unknown code), `Display` (the name), `FromStr`
/// (a known name or any integer), `From<i64>`, and `Serialize` /
/// `Deserialize` through the integer, so unknown codes round-trip unchanged.
macro_rules! int_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            unknown_prefix: $prefix:literal,
            kind: $kind:literal,
            id_name: $id_name:literal,
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $id:literal => $str:literal,
            )*
        }
    ) => {
        $(#[$meta])*
        ///
        /// Codes this version of the crate does not know parse to `Unknown`.
        /// A code that is `Unknown` today may become a named variant in a
        /// minor release, so to stay compatible across releases compare
        /// [`id`](Self::id) rather than the value inside `Unknown`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant,
            )*
            /// A code this version of the crate does not know, kept verbatim.
            ///
            /// Only parsing produces it, and never for one of the known codes.
            Unknown($crate::UnknownId),
        }

        impl $name {
            /// The known codes and their names.
            pub(crate) const KNOWN: &'static [(i64, &'static str)] = &[$(($id, $str)),*];

            /// The code as Withings sends it.
            pub fn id(&self) -> i64 {
                match self {
                    $(Self::$variant => $id,)*
                    Self::Unknown(code) => code.id(),
                }
            }

            /// The variant for a code; an unknown code becomes `Unknown`.
            pub fn from_id(id: i64) -> Self {
                match id {
                    $($id => Self::$variant,)*
                    other => Self::Unknown($crate::UnknownId::new(other)),
                }
            }

            #[doc = concat!("The name of the code, such as `", $prefix, "_999` for an unknown code 999.")]
            pub fn name(&self) -> ::std::borrow::Cow<'static, str> {
                match self {
                    $(Self::$variant => ::std::borrow::Cow::Borrowed($str),)*
                    Self::Unknown(code) => {
                        ::std::borrow::Cow::Owned(format!(concat!($prefix, "_{}"), code.id()))
                    }
                }
            }
        }

        impl ::std::convert::From<i64> for $name {
            fn from(id: i64) -> Self {
                Self::from_id(id)
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::models::ParseNameError;

            /// A known name, or a code as a decimal integer (known or not).
            fn from_str(value: &str) -> ::std::result::Result<Self, Self::Err> {
                if let Ok(id) = value.parse::<i64>() {
                    return Ok(Self::from_id(id));
                }
                match value {
                    $($str => Ok(Self::$variant),)*
                    other => Err($crate::models::ParseNameError {
                        kind: $kind,
                        id_name: $id_name,
                        name: other.to_owned(),
                        known: Self::KNOWN,
                    }),
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(&self.name())
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(
                &self,
                serializer: S,
            ) -> ::std::result::Result<S::Ok, S::Error> {
                serializer.serialize_i64(self.id())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> ::std::result::Result<Self, D::Error> {
                <i64 as ::serde::Deserialize>::deserialize(deserializer).map(Self::from_id)
            }
        }
    };
}

/// Generates a response model whose `Serialize` writes back the keys that
/// were sent, in order (see the [module documentation](self)): the struct
/// with the listed public fields, a private `extra` map with its `extra()`
/// accessor, the private key order, and `Deserialize` / `Serialize`.
macro_rules! wire_model {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$field_meta:meta])*
                pub $field:ident : $ty:ty,
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        #[non_exhaustive]
        pub struct $name {
            $(
                $(#[$field_meta])*
                pub $field: $ty,
            )*
            extra: ::serde_json::Map<::std::string::String, ::serde_json::Value>,
            order: $crate::models::wire::KeyOrder,
        }

        impl $name {
            /// Fields Withings sent that this type does not model, kept
            /// verbatim. They are written back on `Serialize`.
            pub fn extra(&self) -> &::serde_json::Map<::std::string::String, ::serde_json::Value> {
                &self.extra
            }

            /// The JSON keys of the modelled fields.
            #[cfg(test)]
            #[allow(dead_code)]
            pub(crate) const FIELDS: &'static [&'static str] = &[$($crate::models::json_key(stringify!($field))),*];
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> ::std::result::Result<Self, D::Error> {
                #[derive(::serde::Deserialize)]
                struct Wire {
                    $($field: $ty,)*
                    #[serde(flatten)]
                    extra: ::serde_json::Map<::std::string::String, ::serde_json::Value>,
                }

                let (wire, order) = $crate::models::wire::deserialize_ordered::<D, Wire>(
                    deserializer,
                    concat!("struct ", stringify!($name)),
                )?;
                Ok(Self {
                    $($field: wire.$field,)*
                    extra: wire.extra,
                    order,
                })
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(
                &self,
                serializer: S,
            ) -> ::std::result::Result<S::Ok, S::Error> {
                let known = [
                    $((
                        $crate::models::json_key(stringify!($field)),
                        $crate::models::wire::field_value::<_, S::Error>(&self.$field)?,
                    ),)*
                ];
                $crate::models::wire::serialize_ordered(serializer, &self.order, &known, &self.extra)
            }
        }
    };
}

pub(crate) use {int_enum, wire_model};

/// The JSON key of a field: its name without the raw-identifier prefix.
pub(crate) const fn json_key(field: &'static str) -> &'static str {
    match field.as_bytes() {
        [b'r', b'#', rest @ ..] => match std::str::from_utf8(rest) {
            Ok(key) => key,
            Err(_) => field,
        },
        _ => field,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn json_keys_drop_the_raw_identifier_prefix() {
        assert_eq!(json_key("r#type"), "type");
        assert_eq!(json_key("grpid"), "grpid");
    }

    #[test]
    fn int_enums_round_trip_known_and_unknown_codes() {
        for (id, name) in MeasureType::KNOWN {
            let parsed: MeasureType = serde_json::from_value(json!(id)).unwrap();
            assert!(!matches!(parsed, MeasureType::Unknown(_)), "{id}");
            assert_eq!(parsed.id(), *id);
            assert_eq!(parsed.name(), *name);
            assert_eq!(parsed.to_string(), *name);
            assert_eq!(name.parse::<MeasureType>().unwrap(), parsed);
            assert_eq!(serde_json::to_value(parsed).unwrap(), json!(id));
        }
        let unknown: MeasureType = serde_json::from_value(json!(999)).unwrap();
        let MeasureType::Unknown(code) = unknown else {
            panic!("{unknown:?} is not unknown");
        };
        assert_eq!(code.id(), 999);
        assert_eq!(code.to_string(), "999");
        assert_eq!(unknown.name(), "type_999");
        assert_eq!(serde_json::to_value(unknown).unwrap(), json!(999));
        assert_eq!("999".parse::<MeasureType>().unwrap(), unknown);
        assert_eq!(MeasureType::from(1), MeasureType::Weight);
    }

    #[test]
    fn int_enum_names_are_unique() {
        for known in [
            MeasureType::KNOWN,
            SleepState::KNOWN,
            MeasureCategory::KNOWN,
        ] {
            for (i, (id, name)) in known.iter().enumerate() {
                for (other_id, other_name) in &known[i + 1..] {
                    assert_ne!(id, other_id);
                    assert_ne!(name, other_name);
                }
            }
        }
    }

    #[test]
    fn an_int_enum_rejects_a_string_code() {
        assert!(serde_json::from_value::<MeasureType>(Value::from("1")).is_err());
    }
}

#[cfg(test)]
mod round_trip_tests {
    use super::*;
    use serde_json::{Value, json};

    /// Parses `text` as `T` and writes it back.
    fn round_trip<T: serde::de::DeserializeOwned + serde::Serialize>(text: &str) -> String {
        let parsed: T = serde_json::from_str(text).unwrap();
        serde_json::to_string(&parsed).unwrap()
    }

    #[test]
    fn keys_come_back_in_the_order_they_were_sent_with_unknown_ones_in_place() {
        let text = r#"{"measures":[{"unit":-2,"zz":1,"type":1,"value":6845}],"new_field":{"b":1,"a":[2]},"category":1,"date":1794870000,"grpid":2,"model":null}"#;
        assert_eq!(round_trip::<MeasureGroup>(text), text);
    }

    #[test]
    fn absent_fields_stay_absent_and_numbers_keep_their_form() {
        let text = r#"{"startdate":1,"enddate":2,"distance":0,"calories":1.0,"elevation":2.50}"#;
        let written = round_trip::<SleepSegment>(text);
        assert_eq!(
            written,
            r#"{"startdate":1,"enddate":2,"distance":0,"calories":1.0,"elevation":2.5}"#
        );
    }

    #[test]
    fn unknown_fields_are_kept_in_extra() {
        let segment: SleepSegment =
            serde_json::from_value(json!({"startdate": 1, "enddate": 2, "hr": {"1": 60}})).unwrap();
        assert_eq!(segment.extra().get("hr"), Some(&json!({"1": 60})));
        assert_eq!(segment.extra().len(), 1);
        assert!(segment.extra().get("startdate").is_none());
    }

    #[test]
    fn fields_set_after_parsing_follow_the_keys_that_were_sent() {
        let mut segment: SleepSegment =
            serde_json::from_str(r#"{"enddate":2,"x":true,"startdate":1}"#).unwrap();
        segment.model_id = Some(7);
        assert_eq!(
            serde_json::to_string(&segment).unwrap(),
            r#"{"enddate":2,"x":true,"startdate":1,"model_id":7}"#
        );
        // A field that was sent and is cleared is written as null, in place.
        let mut segment: SleepSegment =
            serde_json::from_str(r#"{"model":"a","startdate":1,"enddate":2}"#).unwrap();
        segment.model = None;
        assert_eq!(
            serde_json::to_string(&segment).unwrap(),
            r#"{"model":null,"startdate":1,"enddate":2}"#
        );
    }

    #[test]
    fn equality_ignores_the_order_keys_arrived_in() {
        let a: SleepSegment = serde_json::from_str(r#"{"startdate":1,"enddate":2,"x":1}"#).unwrap();
        let b: SleepSegment = serde_json::from_str(r#"{"x":1,"enddate":2,"startdate":1}"#).unwrap();
        assert_eq!(a, b);
        let c: SleepSegment = serde_json::from_str(r#"{"x":2,"enddate":2,"startdate":1}"#).unwrap();
        assert_ne!(a, c);
    }

    #[test]
    fn a_key_sent_twice_is_written_once() {
        // serde_json keeps the last value of a repeated unknown key.
        let text = r#"{"startdate":1,"x":1,"enddate":2,"x":3}"#;
        assert_eq!(
            round_trip::<SleepSegment>(text),
            r#"{"startdate":1,"x":3,"enddate":2}"#
        );
    }

    #[test]
    fn every_model_round_trips_an_object_with_every_modelled_field() {
        fn check<T: serde::de::DeserializeOwned + serde::Serialize>(value: Value) {
            let text = value.to_string();
            assert_eq!(round_trip::<T>(&text), text);
        }
        check::<Activity>(
            json!({"date": "2026-11-17", "timezone": "Asia/Tokyo", "deviceid": "d", "hash_deviceid": "h", "brand": 18, "is_tracker": false, "modified": 1, "model": "m", "modelid": 1059, "steps": 10}),
        );
        check::<SleepSummary>(
            json!({"id": 1, "timezone": "Asia/Tokyo", "model": 16, "model_id": 93, "startdate": 1, "enddate": 2, "date": "2026-11-17", "created": 3, "modified": 4, "hash_deviceid": "h", "completed": true, "data": {"z": 1, "a": 2.0}}),
        );
        check::<Workout>(
            json!({"id": 1, "category": 1, "timezone": "Asia/Tokyo", "model": 1059, "attrib": 7, "startdate": 1, "enddate": 2, "date": "2026-11-17", "modified": 3, "deviceid": "d", "data": {"steps": 1}}),
        );
        check::<IntradaySample>(json!({"deviceid": "d", "model": "m", "model_id": 1, "steps": 3}));
        check::<Measure>(
            json!({"value": 1, "type": 999, "unit": 0, "algo": 1, "fm": 2, "position": 3}),
        );
    }

    #[test]
    fn a_model_rejects_a_value_that_is_not_an_object() {
        let err = serde_json::from_value::<SleepSegment>(json!([1, 2])).unwrap_err();
        assert!(err.to_string().contains("struct SleepSegment"), "{err}");
    }
}
