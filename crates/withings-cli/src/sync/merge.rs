//! Merging fetched `activity` and `workouts` items into what is stored.
//! Pure: works on file contents and JSON values, never on the disk.
//!
//! Stored lines are kept byte for byte. A fetched item is written as the
//! data commands print it ([`output::json_line`]): compact JSON with its keys
//! in the order Withings sent them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use jiff::civil::Date;
use serde_json::Value;

use crate::output;

/// A line of a stored file that cannot be used. `line` counts from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineError {
    pub line: usize,
    pub reason: String,
}

/// One day of one device in `activity.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityLine {
    date: Date,
    line: String,
}

impl ActivityLine {
    /// An item from a response. Fails without a `date`: the item could not be
    /// placed in the file nor replaced later.
    pub fn from_fetched(value: &Value) -> Result<Self, String> {
        let line = output::json_line(value).map_err(|e| e.to_string())?;
        Self::from_value(value, line)
    }

    fn from_stored(line: &str) -> Result<Self, String> {
        Self::from_value(&parse_stored(line)?, line.to_owned())
    }

    fn from_value(value: &Value, line: String) -> Result<Self, String> {
        let date = object(value)?
            .get("date")
            .and_then(day_of)
            .ok_or_else(|| "an item without a `date` written YYYY-MM-DD".to_owned())?;
        Ok(Self { date, line })
    }
}

/// Parses `activity.jsonl`, refusing a line it cannot use rather than
/// dropping it.
pub fn parse_activity(text: &str) -> Result<Vec<ActivityLine>, LineError> {
    parse_lines(text, ActivityLine::from_stored)
}

/// The newest stored day of `activity.jsonl`.
pub fn newest_activity_day(lines: &[ActivityLine]) -> Option<Date> {
    lines.iter().map(|line| line.date).max()
}

/// What an `activity` merge did, counted in lines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActivityCounts {
    /// Items of the response inside the requested days.
    pub fetched: usize,
    /// Lines added on a day where nothing stored was replaced by them.
    pub new: usize,
    /// Stored lines replaced by a different line of the same day.
    pub updated: usize,
    /// Stored lines inside the requested days that the response no longer has.
    pub removed: usize,
    /// Lines in the file afterwards.
    pub total: usize,
}

/// Merges by day. Several devices can report the same day, so no field
/// identifies one line; instead, inside `start..=end` (the days requested)
/// the response is what Withings has now and replaces every stored line,
/// and stored lines of other days stay. Fetched items dated outside the
/// requested days are left out: they could only be added again on every
/// run, and are stored when a run requests their day.
///
/// The file is sorted by `date`; lines of one day keep their order (the
/// stored order, or the response's).
pub fn merge_activity(
    stored: Vec<ActivityLine>,
    fetched: Vec<ActivityLine>,
    start: Date,
    end: Date,
) -> (Vec<ActivityLine>, ActivityCounts) {
    let requested = |day: Date| start <= day && day <= end;
    let fetched: Vec<ActivityLine> = fetched
        .into_iter()
        .filter(|line| requested(line.date))
        .collect();
    let (replaced, mut merged): (Vec<ActivityLine>, Vec<ActivityLine>) =
        stored.into_iter().partition(|line| requested(line.date));
    let mut counts = ActivityCounts {
        fetched: fetched.len(),
        ..ActivityCounts::default()
    };
    let mut old_by_day: BTreeMap<Date, Vec<&str>> = BTreeMap::new();
    for line in &replaced {
        old_by_day.entry(line.date).or_default().push(&line.line);
    }
    let mut new_by_day: BTreeMap<Date, Vec<&str>> = BTreeMap::new();
    for line in &fetched {
        new_by_day.entry(line.date).or_default().push(&line.line);
    }
    let days: BTreeSet<Date> = old_by_day
        .keys()
        .chain(new_by_day.keys())
        .copied()
        .collect();
    for day in days {
        let mut old = old_by_day.remove(&day).unwrap_or_default();
        let mut added = 0;
        for line in new_by_day.remove(&day).unwrap_or_default() {
            match old.iter().position(|kept| *kept == line) {
                Some(index) => {
                    old.remove(index);
                }
                None => added += 1,
            }
        }
        let updated = added.min(old.len());
        counts.updated += updated;
        counts.new += added - updated;
        counts.removed += old.len() - updated;
    }
    merged.extend(fetched);
    merged.sort_by_key(|line| line.date);
    counts.total = merged.len();
    (merged, counts)
}

/// The bytes of `activity.jsonl`.
pub fn render_activity(lines: &[ActivityLine]) -> Vec<u8> {
    render(lines.iter().map(|line| line.line.as_str()))
}

/// One workout in `workouts.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkoutLine {
    id: i64,
    date: Option<Date>,
    startdate: Option<i64>,
    line: String,
}

impl WorkoutLine {
    /// An item from a response. Fails without an integer `id`: it could
    /// neither replace its earlier version nor be replaced later.
    pub fn from_fetched(value: &Value) -> Result<Self, String> {
        let line = output::json_line(value).map_err(|e| e.to_string())?;
        Self::from_value(value, line)
    }

    fn from_stored(line: &str) -> Result<Self, String> {
        Self::from_value(&parse_stored(line)?, line.to_owned())
    }

    fn from_value(value: &Value, line: String) -> Result<Self, String> {
        let object = object(value)?;
        let id = object
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| "a workout without an integer `id`".to_owned())?;
        Ok(Self {
            id,
            date: object.get("date").and_then(day_of),
            startdate: object.get("startdate").and_then(Value::as_i64),
            line,
        })
    }

    /// The file order: by `date` (workouts without one first), `startdate`,
    /// then `id`.
    fn sort_key(&self) -> (Option<Date>, Option<i64>, i64) {
        (self.date, self.startdate, self.id)
    }
}

/// Parses `workouts.jsonl`, refusing a line it cannot use, and a repeated
/// `id`, rather than dropping anything.
pub fn parse_workouts(text: &str) -> Result<Vec<WorkoutLine>, LineError> {
    let workouts = parse_lines(text, WorkoutLine::from_stored)?;
    let mut seen: HashMap<i64, usize> = HashMap::new();
    for (index, workout) in workouts.iter().enumerate() {
        if let Some(first) = seen.insert(workout.id, index + 1) {
            return Err(LineError {
                line: index + 1,
                reason: format!("repeats the `id` of line {first}"),
            });
        }
    }
    Ok(workouts)
}

/// The newest stored `date` of `workouts.jsonl`.
pub fn newest_workout_day(workouts: &[WorkoutLine]) -> Option<Date> {
    workouts.iter().filter_map(|workout| workout.date).max()
}

/// What a `workouts` merge did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkoutCounts {
    /// Distinct IDs in the response.
    pub fetched: usize,
    /// IDs that were not stored.
    pub new: usize,
    /// Stored IDs whose line changed.
    pub updated: usize,
    /// Workouts in the file afterwards.
    pub total: usize,
}

/// Merges by `id`: a fetched workout replaces the stored one with the same
/// `id` (the last one wins if the response repeats an `id`); stored
/// workouts that were not fetched stay.
pub fn merge_workouts(
    stored: Vec<WorkoutLine>,
    fetched: Vec<WorkoutLine>,
) -> (Vec<WorkoutLine>, WorkoutCounts) {
    let mut fetched_by_id: HashMap<i64, WorkoutLine> = HashMap::new();
    for workout in fetched {
        fetched_by_id.insert(workout.id, workout);
    }
    let mut counts = WorkoutCounts {
        fetched: fetched_by_id.len(),
        ..WorkoutCounts::default()
    };
    let mut merged: HashMap<i64, WorkoutLine> = stored
        .into_iter()
        .map(|workout| (workout.id, workout))
        .collect();
    for (id, workout) in fetched_by_id {
        let line = workout.line.clone();
        match merged.insert(id, workout) {
            None => counts.new += 1,
            Some(old) if old.line != line => counts.updated += 1,
            Some(_) => {}
        }
    }
    let mut merged: Vec<WorkoutLine> = merged.into_values().collect();
    merged.sort_by_key(WorkoutLine::sort_key);
    counts.total = merged.len();
    (merged, counts)
}

/// The bytes of `workouts.jsonl`.
pub fn render_workouts(workouts: &[WorkoutLine]) -> Vec<u8> {
    render(workouts.iter().map(|workout| workout.line.as_str()))
}

fn parse_lines<T>(
    text: &str,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<Vec<T>, LineError> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            parse(line).map_err(|reason| LineError {
                line: index + 1,
                reason,
            })
        })
        .collect()
}

fn render<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    bytes
}

/// Parses a stored line. The reason names a column, never the line: it is
/// health data.
fn parse_stored(line: &str) -> Result<Value, String> {
    serde_json::from_str(line).map_err(|e| format!("not valid JSON (column {})", e.column()))
}

fn object(value: &Value) -> Result<&serde_json::Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| "not a JSON object".to_owned())
}

/// A `date` written exactly `YYYY-MM-DD`, as Withings writes it.
fn day_of(value: &Value) -> Option<Date> {
    let text = value.as_str()?;
    if text.len() != 10 {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use serde_json::json;

    fn lines(bytes: &[u8]) -> Vec<&str> {
        std::str::from_utf8(bytes).unwrap().lines().collect()
    }

    fn activity(value: Value) -> ActivityLine {
        ActivityLine::from_fetched(&value).unwrap()
    }

    fn workout(value: Value) -> WorkoutLine {
        WorkoutLine::from_fetched(&value).unwrap()
    }

    #[test]
    fn fetched_items_are_compact_with_keys_in_the_order_received() {
        let line =
            activity(json!({"steps": 1, "date": "2026-12-01", "calories": 5400.0, "a": null}));
        assert_eq!(
            line.line,
            "{\"steps\":1,\"date\":\"2026-12-01\",\"calories\":5400.0,\"a\":null}"
        );
        let item = json!({"id": 7, "data": {"z": 1, "a": 2}, "date": "2026-12-01"});
        assert_eq!(
            workout(item.clone()).line,
            output::json_line(&item).unwrap()
        );
        assert_eq!(
            workout(item).line,
            "{\"id\":7,\"data\":{\"z\":1,\"a\":2},\"date\":\"2026-12-01\"}"
        );
    }

    #[test]
    fn fetched_items_without_their_key_are_refused() {
        for bad in [json!({"steps": 1}), json!({"date": "2026-12-1"}), json!(3)] {
            assert!(ActivityLine::from_fetched(&bad).is_err(), "{bad}");
        }
        for bad in [json!({"id": "7"}), json!({"id": 7.5}), json!([])] {
            assert!(WorkoutLine::from_fetched(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn stored_lines_that_cannot_be_used_are_errors_naming_the_line() {
        let text = "{\"date\":\"2026-12-01\",\"steps\":1}\n{\"date\":\n";
        assert_eq!(
            parse_activity(text).unwrap_err(),
            LineError {
                line: 2,
                reason: "not valid JSON (column 8)".to_owned()
            }
        );
        let error = parse_activity("{\"date\":\"2026-12-01\"}\n{\"steps\":1}\n").unwrap_err();
        assert_eq!(error.line, 2);
        assert_eq!(error.reason, "an item without a `date` written YYYY-MM-DD");
        let error = parse_activity("\n").unwrap_err();
        assert_eq!(error.line, 1);
        let error = parse_workouts("{\"id\":1}\n{\"id\":2}\n{\"id\":1}\n").unwrap_err();
        assert_eq!(
            error,
            LineError {
                line: 3,
                reason: "repeats the `id` of line 1".to_owned()
            }
        );
        let error = parse_workouts("{\"id\":1}\n{\"date\":\"2026-12-01\"}\n").unwrap_err();
        assert_eq!(error.line, 2);
        assert_eq!(error.reason, "a workout without an integer `id`");
        // The reason never quotes the line: it is health data.
        let error = parse_activity("{\"date\":\"2026-12-01\",\"secret\":12345,}\n").unwrap_err();
        assert!(!error.reason.contains("12345"), "{error:?}");
    }

    #[test]
    fn the_newest_day_is_the_state_of_a_collection() {
        let stored = parse_activity(
            "{\"date\":\"2026-11-03\"}\n{\"date\":\"2026-11-09\"}\n{\"date\":\"2026-11-01\"}\n",
        )
        .unwrap();
        assert_eq!(newest_activity_day(&stored), Some(date(2026, 11, 9)));
        assert_eq!(newest_activity_day(&[]), None);
        let stored = parse_workouts("{\"id\":1}\n{\"id\":2,\"date\":\"2026-11-02\"}\n").unwrap();
        assert_eq!(newest_workout_day(&stored), Some(date(2026, 11, 2)));
        assert_eq!(
            newest_workout_day(&parse_workouts("{\"id\":1}\n").unwrap()),
            None
        );
    }

    /// Inside the requested days the response replaces what is stored, a
    /// line Withings no longer returns included; outside them, stored lines
    /// stay byte for byte (key order and spacing included).
    #[test]
    fn activity_is_replaced_inside_the_requested_days_only() {
        let stored = parse_activity(
            "{\"date\":\"2026-11-30\", \"steps\":1}\n\
             {\"steps\":2,\"date\":\"2026-12-02\",\"deviceid\":\"a\"}\n\
             {\"steps\":3,\"date\":\"2026-12-02\",\"deviceid\":\"b\"}\n\
             {\"steps\":4,\"date\":\"2026-12-03\"}\n\
             {\"steps\":5,\"date\":\"2026-12-04\"}\n",
        )
        .unwrap();
        let fetched = vec![
            activity(json!({"steps": 50, "date": "2026-12-04"})),
            activity(json!({"steps": 2, "date": "2026-12-02", "deviceid": "a"})),
            activity(json!({"steps": 33, "date": "2026-12-02", "deviceid": "b"})),
            activity(json!({"steps": 6, "date": "2026-12-05"})),
            activity(json!({"steps": 9, "date": "2026-11-20"})),
        ];
        let (merged, counts) =
            merge_activity(stored, fetched, date(2026, 12, 1), date(2026, 12, 6));
        assert_eq!(
            lines(&render_activity(&merged)),
            [
                "{\"date\":\"2026-11-30\", \"steps\":1}",
                "{\"steps\":2,\"date\":\"2026-12-02\",\"deviceid\":\"a\"}",
                "{\"steps\":33,\"date\":\"2026-12-02\",\"deviceid\":\"b\"}",
                "{\"steps\":50,\"date\":\"2026-12-04\"}",
                "{\"steps\":6,\"date\":\"2026-12-05\"}",
            ]
        );
        assert_eq!(
            counts,
            ActivityCounts {
                fetched: 4,
                new: 1,
                updated: 2,
                removed: 1,
                total: 5
            }
        );
    }

    #[test]
    fn unchanged_activity_merges_to_the_same_bytes() {
        let text = "{\"steps\":2,\"date\":\"2026-12-02\"}\n{\"steps\":4,\"date\":\"2026-12-03\"}\n";
        let fetched = vec![
            activity(json!({"steps": 4, "date": "2026-12-03"})),
            activity(json!({"steps": 2, "date": "2026-12-02"})),
        ];
        let (merged, counts) = merge_activity(
            parse_activity(text).unwrap(),
            fetched,
            date(2026, 12, 1),
            date(2026, 12, 6),
        );
        assert_eq!(render_activity(&merged), text.as_bytes());
        assert_eq!((counts.new, counts.updated, counts.removed), (0, 0, 0));
    }

    #[test]
    fn workouts_merge_by_id_and_sort_by_date_start_and_id() {
        let stored = parse_workouts(
            "{\"id\":3, \"date\":\"2026-11-01\",\"startdate\":10}\n\
             {\"id\":1,\"date\":\"2026-12-02\",\"startdate\":200,\"v\":1}\n\
             {\"id\":2,\"date\":\"2026-12-02\",\"startdate\":100}\n",
        )
        .unwrap();
        let fetched = vec![
            workout(json!({"id": 1, "date": "2026-12-02", "startdate": 200, "v": 2})),
            workout(json!({"id": 2, "date": "2026-12-02", "startdate": 100})),
            workout(json!({"id": 5, "date": "2026-12-02", "startdate": 100})),
            workout(json!({"id": 4, "startdate": 1})),
        ];
        let (merged, counts) = merge_workouts(stored, fetched);
        assert_eq!(
            lines(&render_workouts(&merged)),
            [
                "{\"id\":4,\"startdate\":1}",
                "{\"id\":3, \"date\":\"2026-11-01\",\"startdate\":10}",
                "{\"id\":2,\"date\":\"2026-12-02\",\"startdate\":100}",
                "{\"id\":5,\"date\":\"2026-12-02\",\"startdate\":100}",
                "{\"id\":1,\"date\":\"2026-12-02\",\"startdate\":200,\"v\":2}",
            ]
        );
        assert_eq!(
            counts,
            WorkoutCounts {
                fetched: 4,
                new: 2,
                updated: 1,
                total: 5
            }
        );
    }

    #[test]
    fn a_repeated_id_in_the_response_keeps_the_last() {
        let (merged, counts) = merge_workouts(
            Vec::new(),
            vec![
                workout(json!({"id": 1, "v": 1})),
                workout(json!({"id": 1, "v": 2})),
            ],
        );
        assert_eq!(lines(&render_workouts(&merged)), ["{\"id\":1,\"v\":2}"]);
        assert_eq!(counts.fetched, 1);
    }
}
