//! Sleep segments (`v2/sleep get`): one item per stretch of a single sleep
//! state, from Withings devices and from Apple Health alike.

use std::collections::BTreeSet;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Map, Value};

use super::{int_enum, wire_model};
use crate::http::decode_value;
use crate::{Error, OffsetDateTime, Result};

int_enum! {
    /// The `state` of a [`SleepSegment`].
    ///
    /// Looser than the spec: codes 4 (manual), 5 (unspecified) and 15 (out
    /// of bed) are documented but parse to `Unknown` (named `state_4`, ...).
    /// The `withings` CLI has always printed them that way, and Apple Health
    /// data can carry them, so naming them waits for a deliberate release.
    pub enum SleepState {
        unknown_prefix: "state",
        kind: "sleep state",
        id_name: "state",
        /// `0`: awake.
        Awake = 0 => "awake",
        /// `1`: light sleep.
        Light = 1 => "light",
        /// `2`: deep sleep.
        Deep = 2 => "deep",
        /// `3`: REM sleep.
        Rem = 3 => "rem",
    }
}

wire_model! {
    /// A segment of `v2/sleep get`: one stretch of one sleep state.
    ///
    /// The data fields asked for with `data_fields` (`hr`, `rr`, `snoring`,
    /// `sdnn_1`, `rmssd`, `hrv_quality`, `mvt_score`, ...) are objects keyed
    /// by Unix time, and which ones arrive depends on the device; they are
    /// kept in [`extra`](Self::extra).
    ///
    /// Differences from the spec: the spec describes the response's `series`
    /// as one object, but Withings sends an array of segments. `startdate`
    /// and `enddate` are required here (the spec marks nothing as required),
    /// because a segment without its times cannot be placed.
    pub struct SleepSegment {
        /// Unix time the segment starts.
        pub startdate: i64,
        /// Unix time the segment ends.
        pub enddate: i64,
        /// The sleep state.
        pub state: Option<SleepState>,
        /// Device model, such as `Aura Sensor V2` or
        /// `HealthKit step Apple Watch tracker`.
        pub model: Option<String>,
        /// Device model ID.
        pub model_id: Option<i64>,
    }
}

impl SleepSegment {
    /// The segment as a flat JSON object in `tz`, as the `withings
    /// sleep-detail` command prints it: `start` and `end` (RFC 3339 local
    /// times), `state` (its [name](SleepState::name), or `null` if absent),
    /// then every other key as sent, in the order sent.
    ///
    /// The keys are inserted in that order; a `serde_json::Map` keeps it only
    /// with serde_json's `preserve_order` feature.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidResponse`] if `startdate` or `enddate` is outside the
    /// instants `jiff` can represent.
    pub fn to_local_row(&self, tz: &TimeZone) -> Result<Map<String, Value>> {
        let local = |unix: i64| {
            Timestamp::from_second(unix)
                .map(|t| Value::String(OffsetDateTime::in_zone(t, tz).to_string()))
                .map_err(|_| {
                    Error::invalid_response(
                        "Withings sent a sleep segment time outside the supported range; \
                         report it if it persists",
                    )
                })
        };
        let mut row = Map::new();
        row.insert("start".into(), local(self.startdate)?);
        row.insert("end".into(), local(self.enddate)?);
        row.insert(
            "state".into(),
            self.state
                .map_or(Value::Null, |s| Value::String(s.name().into_owned())),
        );
        let Value::Object(fields) = serde_json::to_value(self)
            .map_err(|_| Error::invalid_response("a sleep segment could not be written as JSON"))?
        else {
            return Ok(row);
        };
        row.extend(
            fields
                .into_iter()
                .filter(|(k, _)| !matches!(k.as_str(), "startdate" | "enddate" | "state")),
        );
        Ok(row)
    }

    /// What makes two segments the same: the same times, state and source.
    fn identity(&self) -> (i64, i64, Option<i64>, Option<i64>) {
        (
            self.startdate,
            self.enddate,
            self.state.map(|s| s.id()),
            self.model_id,
        )
    }
}

/// Segments from several, possibly overlapping, requests (such as the day
/// windows of [`Client::sleep_segments`](crate::Client::sleep_segments)):
/// the first of the segments with the same `startdate`, `enddate`, `state`
/// and `model_id` is kept, and the result is sorted by `startdate`, then
/// `model_id` (a missing one first), keeping the order of ties.
pub fn dedup_segments(segments: Vec<SleepSegment>) -> Vec<SleepSegment> {
    let mut seen = BTreeSet::new();
    let mut kept: Vec<SleepSegment> = segments
        .into_iter()
        .filter(|segment| seen.insert(segment.identity()))
        .collect();
    kept.sort_by_key(|segment| (segment.startdate, segment.model_id));
    kept
}

/// The segments of one `v2/sleep get` body. A `series` that is not an array
/// (absent, `null`, `{}`) has no segments, and items that are not objects
/// are skipped, as the CLI always did.
pub(crate) fn segments_from_body(body: Value) -> Result<Vec<SleepSegment>> {
    let Value::Object(mut body) = body else {
        return Ok(Vec::new());
    };
    let Some(Value::Array(items)) = body.remove("series") else {
        return Ok(Vec::new());
    };
    items
        .into_iter()
        .enumerate()
        .filter(|(_, item)| item.is_object())
        .map(|(i, item)| decode_value(item, &format!("body.series[{i}]")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::Offset;
    use serde_json::json;

    fn tokyo() -> TimeZone {
        TimeZone::fixed(Offset::constant(9))
    }

    fn segment(value: Value) -> SleepSegment {
        serde_json::from_value(value).unwrap()
    }

    fn rows(items: &[Value]) -> Vec<Value> {
        let segments = items.iter().cloned().map(segment).collect();
        dedup_segments(segments)
            .iter()
            .map(|s| Value::Object(s.to_local_row(&tokyo()).unwrap()))
            .collect()
    }

    #[test]
    fn names_the_state_and_shows_local_times() {
        let items = [
            json!({"startdate": 1794929776, "state": 2, "enddate": 1794930739, "model": "HealthKit step Apple Watch tracker", "hr": {"1794930010": 61}, "model_id": 1058}),
        ];
        let out = rows(&items);
        assert_eq!(
            out,
            [
                json!({"start": "2026-11-18T00:36:16+09:00", "end": "2026-11-18T00:52:19+09:00", "state": "deep", "model": "HealthKit step Apple Watch tracker", "hr": {"1794930010": 61}, "model_id": 1058})
            ]
        );
        // The CLI prints the keys in this order.
        assert_eq!(
            serde_json::to_string(&out[0]).unwrap(),
            r#"{"start":"2026-11-18T00:36:16+09:00","end":"2026-11-18T00:52:19+09:00","state":"deep","model":"HealthKit step Apple Watch tracker","hr":{"1794930010":61},"model_id":1058}"#
        );
        let unknown = rows(&[json!({"startdate": 0, "enddate": 1, "state": 9})]);
        assert_eq!(unknown[0]["state"], "state_9");
    }

    #[test]
    fn a_missing_state_is_null() {
        let out = rows(&[json!({"startdate": 0, "enddate": 1})]);
        assert_eq!(
            serde_json::to_string(&out[0]).unwrap(),
            r#"{"start":"1970-01-01T09:00:00+09:00","end":"1970-01-01T09:00:01+09:00","state":null}"#
        );
    }

    #[test]
    fn drops_segments_returned_twice_and_sorts_them() {
        let later = json!({"startdate": 200, "enddate": 300, "state": 1, "model_id": 1058});
        let earlier = json!({"startdate": 100, "enddate": 200, "state": 3, "model_id": 1058});
        let other_source = json!({"startdate": 100, "enddate": 200, "state": 3, "model_id": 1059});
        let out = rows(&[later.clone(), earlier.clone(), later, other_source]);
        let summary: Vec<_> = out
            .iter()
            .map(|s| (s["state"].clone(), s["model_id"].clone()))
            .collect();
        assert_eq!(
            summary,
            [
                (json!("rem"), json!(1058)),
                (json!("rem"), json!(1059)),
                (json!("light"), json!(1058))
            ]
        );
    }

    #[test]
    fn segments_differing_in_one_identity_field_are_both_kept() {
        let base = json!({"startdate": 100, "enddate": 200, "state": 1, "model_id": 1});
        let mut variants = vec![base.clone(), base.clone()];
        for (key, value) in [
            ("startdate", json!(101)),
            ("enddate", json!(201)),
            ("state", json!(2)),
            ("model_id", json!(2)),
        ] {
            let mut changed = base.clone();
            changed[key] = value;
            variants.push(changed);
        }
        assert_eq!(rows(&variants).len(), 5);
    }

    #[test]
    fn the_first_of_duplicates_is_kept_and_ties_keep_their_order() {
        let first = segment(json!({"startdate": 1, "enddate": 2, "model": "first"}));
        let second = segment(json!({"startdate": 1, "enddate": 2, "model": "second"}));
        let kept = dedup_segments(vec![first, second]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].model.as_deref(), Some("first"));
        // Same start and model_id, different end: order as received.
        let a = segment(json!({"startdate": 5, "enddate": 9}));
        let b = segment(json!({"startdate": 5, "enddate": 7}));
        let kept = dedup_segments(vec![a, b]);
        assert_eq!(kept.iter().map(|s| s.enddate).collect::<Vec<_>>(), [9, 7]);
        // A missing model_id sorts before a present one.
        let with = segment(json!({"startdate": 5, "enddate": 9, "model_id": 1}));
        let without = segment(json!({"startdate": 5, "enddate": 8}));
        let kept = dedup_segments(vec![with, without]);
        assert_eq!(kept[0].model_id, None);
    }

    #[test]
    fn ties_keep_the_order_they_arrived_in_even_when_there_are_many() {
        // Small inputs sort stably even with an unstable sort; many do not.
        let segments: Vec<SleepSegment> = (0..300)
            .map(|i| segment(json!({"startdate": (i * 7) % 5, "enddate": i, "model_id": 1})))
            .collect();
        let kept = dedup_segments(segments);
        for pair in kept.windows(2) {
            if pair[0].startdate == pair[1].startdate {
                assert!(pair[0].enddate < pair[1].enddate, "ties were reordered");
            }
        }
    }

    #[test]
    fn rejects_a_segment_without_times() {
        let err = segments_from_body(json!({"series": [{"state": 1}]})).unwrap_err();
        let Error::Decode { path, .. } = &err else {
            panic!("{err:?}");
        };
        assert!(path.contains("startdate"), "{path}");
        assert!(path.starts_with("body.series[0]"), "{path}");
    }

    #[test]
    fn a_body_without_a_series_array_has_no_segments() {
        for body in [
            json!({}),
            json!({"series": null}),
            json!({"series": {}}),
            json!({"series": []}),
            json!([]),
        ] {
            assert!(
                segments_from_body(body.clone()).unwrap().is_empty(),
                "{body}"
            );
        }
        let skipped =
            segments_from_body(json!({"series": [1, {"startdate": 1, "enddate": 2}]})).unwrap();
        assert_eq!(skipped.len(), 1);
    }
}
