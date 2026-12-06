//! Every fixture parses into its model, and writing a parsed item back gives
//! the item exactly as sent: same keys, same order, same numbers. (The
//! dev-dependency on serde_json enables `preserve_order`, so the fixtures'
//! own key order is the reference.)

mod common;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use withings::jiff::tz::TimeZone;
use withings::models::{
    Activity, IntradaySample, MeasureGroup, MeasureType, SleepSegment, SleepState, SleepSummary,
    Workout, dedup_segments, to_records,
};

use common::fixture;

/// Parses every item under `list_key` of a fixture and checks that writing
/// it back gives the original text.
fn items<T: DeserializeOwned + Serialize>(name: &str, list_key: &str) -> Vec<T> {
    let body = fixture(name);
    let list = body[list_key].as_array().unwrap();
    assert!(!list.is_empty(), "{name}");
    list.iter()
        .map(|item| {
            let parsed: T =
                serde_json::from_value(item.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(
                serde_json::to_string(&parsed).unwrap(),
                item.to_string(),
                "{name} does not round-trip"
            );
            parsed
        })
        .collect()
}

#[test]
fn measure_groups_round_trip() {
    let groups: Vec<MeasureGroup> = items("measure_getmeas.json", "measuregrps");
    assert_eq!(groups[0].grpid, 12);
    assert_eq!(groups[0].measures[0].r#type, MeasureType::Weight);
    assert_eq!(groups[0].measures[0].scaled(), 65.75);
    assert_eq!(groups[0].measures[2].r#type.name(), "type_999");
    assert_eq!(
        groups[1].extra().get("is_inconclusive"),
        Some(&Value::Bool(false))
    );
}

#[test]
fn measure_groups_become_the_cli_records() {
    let groups: Vec<MeasureGroup> = items("measure_getmeas.json", "measuregrps");
    let lines: Vec<String> = to_records(&groups, &TimeZone::fixed(withings::jiff::tz::offset(2)))
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect();
    assert_eq!(
        lines,
        [
            r#"{"date":"2020-07-08T00:00:00+02:00","grpid":11,"category":"goal","weight":63.0}"#,
            r#"{"date":"2020-07-09T00:00:00+02:00","grpid":12,"category":"real","fat_ratio":18.5,"type_999":3.0,"weight":65.75}"#,
        ]
    );
}

#[test]
fn activities_round_trip() {
    let activities: Vec<Activity> = items("measure_getactivity.json", "activities");
    assert_eq!(activities[0].modelid, Some(59));
    assert_eq!(activities[0].extra()["steps"], 6200);
    assert_eq!(activities[1].deviceid, None);
}

#[test]
fn sleep_summaries_round_trip() {
    let nights: Vec<SleepSummary> = items("sleep_getsummary.json", "series");
    assert_eq!(nights[0].model, Some(32));
    assert_eq!(nights[0].data.as_ref().unwrap()["sleep_score"], 80);
}

#[test]
fn workouts_round_trip() {
    let workouts: Vec<Workout> = items("measure_getworkouts.json", "series");
    assert_eq!(workouts[0].category, Some(36));
}

#[test]
fn sleep_segments_round_trip_and_become_the_cli_rows() {
    let segments: Vec<SleepSegment> = items("sleep_get.json", "series");
    assert_eq!(segments[0].state, Some(SleepState::Deep));
    assert_eq!(segments[2].state.unwrap().name(), "state_5");
    let tokyo = TimeZone::fixed(withings::jiff::tz::offset(9));
    let rows: Vec<String> = dedup_segments(segments)
        .iter()
        .map(|s| serde_json::to_string(&s.to_local_row(&tokyo).unwrap()).unwrap())
        .collect();
    assert_eq!(
        rows,
        [
            r#"{"start":"2020-07-08T07:00:00+09:00","end":"2020-07-08T19:00:00+09:00","state":"light","model":"Aura Sensor V2","model_id":63,"hr":{"1594159200":60},"rr":{"1594159200":14},"snoring":{"1594159200":0},"sdnn_1":{"1594159200":42.5}}"#,
            r#"{"start":"2020-07-08T19:00:00+09:00","end":"2020-07-08T19:10:00+09:00","state":"state_5","model_id":1058}"#,
            r#"{"start":"2026-11-18T00:36:16+09:00","end":"2026-11-18T00:52:19+09:00","state":"deep","model":"HealthKit step Apple Watch tracker","hr":{"1794930010":61,"1794929900":63},"model_id":1058}"#,
        ]
    );
}

#[test]
fn intraday_samples_round_trip() {
    let body = fixture("measure_getintradayactivity.json");
    for (key, sample) in body["series"].as_object().unwrap() {
        let parsed: IntradaySample = serde_json::from_value(sample.clone()).unwrap();
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            sample.to_string(),
            "{key}"
        );
    }
}
