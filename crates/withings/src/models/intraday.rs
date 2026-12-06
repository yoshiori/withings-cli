//! Minute-level activity (`v2/measure getintradayactivity`). Withings sends
//! `series` as an object keyed by Unix time; each key becomes an
//! [`IntradayEntry`].

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Map, Value};

use super::wire_model;
use crate::http::decode_value;
use crate::{Error, OffsetDateTime, Result};

wire_model! {
    /// The values of one instant of `v2/measure getintradayactivity`.
    ///
    /// Which values arrive (`steps`, `elevation`, `calories`, `distance`,
    /// `stroke`, `pool_lap`, `duration`, `heart_rate`, `spo2_auto`, `rmssd`,
    /// `sdnn1`, `hrv_quality`, `core_body_temperature`, `rr`,
    /// `chest_movement_rate`, ...) depends on the device and on
    /// `data_fields`, so they are kept in [`extra`](Self::extra), where
    /// numbers keep the form they were sent in.
    pub struct IntradaySample {
        /// ID of the device that tracked the data.
        pub deviceid: Option<String>,
        /// Device model, such as `ScanWatch` or `HealthKit other step tracker`.
        pub model: Option<String>,
        /// Device model ID.
        pub model_id: Option<i64>,
    }
}

/// One instant of `v2/measure getintradayactivity`: the key of the `series`
/// object and its values.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct IntradayEntry {
    /// The instant (the key of the `series` object).
    pub time: Timestamp,
    /// The values sent for it.
    pub sample: IntradaySample,
}

impl IntradayEntry {
    /// The entry as a flat JSON object in `tz`, as the `withings intraday`
    /// command prints it: `time` (an RFC 3339 local time), then the sample's
    /// keys as sent, in the order sent.
    ///
    /// The keys are inserted in that order; a `serde_json::Map` keeps it only
    /// with serde_json's `preserve_order` feature.
    pub fn to_local_row(&self, tz: &TimeZone) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert(
            "time".into(),
            Value::String(OffsetDateTime::in_zone(self.time, tz).to_string()),
        );
        if let Ok(Value::Object(fields)) = serde_json::to_value(&self.sample) {
            row.extend(fields);
        }
        row
    }
}

/// The entries of one `getintradayactivity` body, oldest first. An empty
/// answer comes as `{}`, `[]`, `null` or without `series`. A value that is
/// not an object is an entry without values, as the CLI always printed it.
pub(crate) fn entries_from_body(body: Value) -> Result<Vec<IntradayEntry>> {
    let series = match body {
        Value::Object(mut body) => body.remove("series"),
        _ => None,
    };
    let series = match series {
        Some(Value::Object(series)) => series,
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) if items.is_empty() => return Ok(Vec::new()),
        Some(_) => {
            return Err(Error::invalid_response(
                "Withings sent the intraday `series` in an unexpected shape (expected an \
                 object keyed by Unix time); report it if it persists",
            ));
        }
    };
    let mut entries = Vec::with_capacity(series.len());
    for (key, fields) in series {
        let time = key
            .parse::<i64>()
            .ok()
            .and_then(|unix| Timestamp::from_second(unix).ok())
            .ok_or_else(|| {
                Error::invalid_response(
                    "Withings sent an intraday `series` key that is not a Unix time in the \
                     supported range; report it if it persists",
                )
            })?;
        let fields = if fields.is_object() {
            fields
        } else {
            Value::Object(Map::new())
        };
        // The key (a time) stays out of the error path, like every value.
        let sample = decode_value(fields, "body.series")?;
        entries.push(IntradayEntry { time, sample });
    }
    entries.sort_by_key(|entry| entry.time);
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::Offset;
    use serde_json::json;

    fn tokyo() -> TimeZone {
        TimeZone::fixed(Offset::constant(9))
    }

    fn rows(body: Value) -> Result<Vec<Value>> {
        Ok(entries_from_body(body)?
            .iter()
            .map(|e| Value::Object(e.to_local_row(&tokyo())))
            .collect())
    }

    #[test]
    fn turns_the_series_object_into_rows() {
        let body = json!({"series": {
            "1794930060": {"heart_rate": 63, "model": "HealthKit other step tracker", "model_id": 1059},
            "1794930000": {"steps": 12, "distance": 9.5, "model_id": 1059}
        }});
        let out = rows(body).unwrap();
        assert_eq!(
            out,
            [
                json!({"time": "2026-11-18T00:40:00+09:00", "steps": 12, "distance": 9.5, "model_id": 1059}),
                json!({"time": "2026-11-18T00:41:00+09:00", "heart_rate": 63, "model": "HealthKit other step tracker", "model_id": 1059}),
            ]
        );
        // The CLI prints the keys in this order, numbers as sent.
        assert_eq!(
            serde_json::to_string(&out[1]).unwrap(),
            r#"{"time":"2026-11-18T00:41:00+09:00","heart_rate":63,"model":"HealthKit other step tracker","model_id":1059}"#
        );
    }

    #[test]
    fn an_empty_series_has_no_rows() {
        assert!(rows(json!({"series": {}})).unwrap().is_empty());
        assert!(rows(json!({"series": []})).unwrap().is_empty());
        assert!(rows(json!({})).unwrap().is_empty());
        assert!(rows(json!({"series": null})).unwrap().is_empty());
    }

    #[test]
    fn rejects_a_key_that_is_not_a_time() {
        let err = rows(json!({"series": {"soon": {"steps": 1}}})).unwrap_err();
        assert!(matches!(err, Error::InvalidResponse { .. }), "{err:?}");
        // The key is not repeated: it could be a time, which is health data.
        assert!(!err.to_string().contains("soon"), "{err}");
    }

    #[test]
    fn rejects_a_series_of_another_shape() {
        for series in [json!([{"steps": 1}]), json!(3), json!("x")] {
            let err = rows(json!({ "series": series })).unwrap_err();
            assert!(matches!(err, Error::InvalidResponse { .. }), "{err:?}");
        }
    }

    #[test]
    fn a_value_that_is_not_an_object_is_a_row_with_only_the_time() {
        let out = rows(json!({"series": {"0": null}})).unwrap();
        assert_eq!(out, [json!({"time": "1970-01-01T09:00:00+09:00"})]);
    }

    #[test]
    fn a_sample_of_the_wrong_type_names_its_path() {
        let err = rows(json!({"series": {"60": {"model_id": "x"}}})).unwrap_err();
        let Error::Decode { path, .. } = &err else {
            panic!("{err:?}");
        };
        assert_eq!(path, "body.series.model_id");
    }
}
