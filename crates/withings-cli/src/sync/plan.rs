//! Which parts `sync` fetches and over which days. Pure: the stored state
//! and "today" are passed in.

use jiff::ToSpan as _;
use jiff::civil::Date;

use crate::error::CliError;

/// Withings revises recent days (a device syncs late, a workout is edited),
/// so a later run of `activity` and `workouts` refetches this many days
/// before the newest stored `date`.
pub const COLLECTION_OVERLAP_DAYS: i64 = 7;
/// `--days` when not given: a watch can sync to Apple Health hours late, so
/// one day is not enough.
pub const DEFAULT_DAYS: u32 = 3;
/// The largest `--days`; a longer backfill is what `--since` is for.
pub const MAX_DAYS: u32 = 3660;
/// The longest range of one `getactivity` request. Asked for a very long
/// range, Withings answers with two differing items per day (and an
/// `offset` that does not match the page size), none of them what a short
/// request returns for that day (observed 2026-12-06: the whole history in
/// one request gave 7,195 items for 3,714 days, while ranges of up to 371
/// days gave one item per day). 180 days is well inside what worked, and
/// one page of at most 200 items per window.
pub const ACTIVITY_CHUNK_DAYS: i64 = 180;
/// The span suggested in the error that asks for `--since` on a first run.
const SUGGESTED_FIRST_DAYS: i64 = 30;

/// One part of the sync, in the order the parts are synced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Every measure group, replacing `measurements.jsonl`.
    Measurements,
    /// Sleep segments into `sleep/<day>.jsonl`, one request per day.
    Sleep,
    /// Intraday samples into `intraday/<day>.jsonl`, one request per day.
    Intraday,
    /// Daily activity, merged by day into `activity.jsonl`.
    Activity,
    /// Workouts, merged by `id` into `workouts.jsonl`.
    Workouts,
}

impl Part {
    pub const ALL: [Self; 5] = [
        Self::Measurements,
        Self::Sleep,
        Self::Intraday,
        Self::Activity,
        Self::Workouts,
    ];

    /// The name for `--only`, also the file or directory name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Measurements => "measurements",
            Self::Sleep => "sleep",
            Self::Intraday => "intraday",
            Self::Activity => "activity",
            Self::Workouts => "workouts",
        }
    }

    /// Whether the part keeps one file per day.
    pub fn is_daily(self) -> bool {
        matches!(self, Self::Sleep | Self::Intraday)
    }

    /// Whether the part resumes from what it stored (`activity`, `workouts`).
    pub fn is_collection(self) -> bool {
        matches!(self, Self::Activity | Self::Workouts)
    }
}

/// The parts to sync: all when `names` is empty, else the named ones
/// (deduplicated), in [`Part::ALL`] order.
pub fn select(names: &[String]) -> Result<Vec<Part>, CliError> {
    if names.is_empty() {
        return Ok(Part::ALL.to_vec());
    }
    let mut wanted = Vec::with_capacity(names.len());
    for name in names {
        let part = Part::ALL
            .into_iter()
            .find(|part| part.name() == name)
            .ok_or_else(|| {
                CliError::usage(format!(
                    "--only: unknown part {name:?}; pass some of {}, comma-separated",
                    Part::ALL.map(Part::name).join(", ")
                ))
            })?;
        wanted.push(part);
    }
    Ok(Part::ALL
        .into_iter()
        .filter(|part| wanted.contains(part))
        .collect())
}

/// What is stored for a collection part before the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    /// No file: never synced.
    Missing,
    /// Synced before, but no line has a `date`.
    Empty,
    /// The newest `date` stored.
    Newest(Date),
}

/// The command-line options that steer the days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub since: Option<Date>,
    pub days: u32,
}

/// What to request for one part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    /// Everything there is (`measurements`).
    Everything,
    /// The local days from `start` through `end`, both included: one
    /// request per day for `sleep` and `intraday`, `startdateymd` /
    /// `enddateymd` for `activity` and `workouts`.
    Days { start: Date, end: Date },
}

/// Each part with its fetch, or with the reason it cannot be synced.
pub type Planned = Vec<(Part, Result<Fetch, CliError>)>;

/// Checks the options that need no stored state.
pub fn check_options(options: Options, today: Date) -> Result<(), CliError> {
    if let Some(since) = options.since
        && since > today
    {
        return Err(CliError::usage(format!(
            "--since {since} is in the future (today is {today}); pass a day on or before today"
        )));
    }
    if !(1..=MAX_DAYS).contains(&options.days) {
        return Err(CliError::usage(format!(
            "--days {} is out of range; pass 1 to {MAX_DAYS}, or --since for a longer backfill",
            options.days
        )));
    }
    Ok(())
}

/// Plans every part from what is stored for it (only `activity` and
/// `workouts` look at it; a state that could not be read fails its part).
///
/// A first run of `activity` or `workouts` without `--since` fails that
/// part with a usage error while the others run; when every selected part
/// is such a first run, nothing could run and the whole command is a usage
/// error.
pub fn plan(
    parts: Vec<(Part, Result<Stored, CliError>)>,
    options: Options,
    today: Date,
) -> Result<Planned, CliError> {
    check_options(options, today)?;
    let total = parts.len();
    let mut need_since = Vec::new();
    let planned: Planned = parts
        .into_iter()
        .map(|(part, stored)| {
            let fetch = stored.and_then(|stored| {
                plan_one(part, stored, options, today).ok_or_else(|| {
                    need_since.push(part.name());
                    first_run_error(&[part.name()], today)
                })
            });
            (part, fetch)
        })
        .collect();
    if total > 0 && need_since.len() == total {
        return Err(first_run_error(&need_since, today));
    }
    Ok(planned)
}

fn first_run_error(names: &[&str], today: Date) -> CliError {
    let example = today
        .checked_sub(SUGGESTED_FIRST_DAYS.days())
        .unwrap_or(today);
    CliError::usage(format!(
        "nothing is stored yet for {}; pass --since YYYY-MM-DD to say where the first sync \
         starts (--since {example} fetches the last {SUGGESTED_FIRST_DAYS} days)",
        names.join(", ")
    ))
}

/// `None` when the start is unknown: a first run of a collection without
/// `--since`.
fn plan_one(part: Part, stored: Stored, options: Options, today: Date) -> Option<Fetch> {
    let start = match part {
        Part::Measurements => return Some(Fetch::Everything),
        Part::Sleep | Part::Intraday => {
            let last_days = today.saturating_sub(i64::from(options.days - 1).days());
            options
                .since
                .map_or(last_days, |since| since.min(last_days))
        }
        Part::Activity | Part::Workouts => {
            let resume = match stored {
                Stored::Missing => None,
                Stored::Empty => Some(today),
                Stored::Newest(day) => Some(day),
            }
            .map(|day| day.saturating_sub(COLLECTION_OVERLAP_DAYS.days()));
            match (resume, options.since) {
                (Some(resume), Some(since)) => resume.min(since),
                (Some(day), None) | (None, Some(day)) => day,
                (None, None) => return None,
            }
        }
    };
    // A stored day in the future (a clock or time-zone change) must not
    // produce an empty range.
    Some(Fetch::Days {
        start: start.min(today),
        end: today,
    })
}

/// Splits `start..=end` into consecutive ranges of at most `max_days` days,
/// oldest first, together covering every day once. Empty when `start` is
/// after `end`.
pub fn chunks(start: Date, end: Date, max_days: i64) -> Vec<(Date, Date)> {
    let mut chunks = Vec::new();
    let mut first = start;
    while first <= end {
        let last = first
            .checked_add((max_days - 1).days())
            .map_or(end, |last| last.min(end));
        chunks.push((first, last));
        match last.tomorrow() {
            Ok(next) => first = next,
            Err(_) => break,
        }
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const TODAY: Date = date(2026, 12, 6);

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn options(since: Option<Date>, days: u32) -> Options {
        Options { since, days }
    }

    const DEFAULT: Options = Options {
        since: None,
        days: DEFAULT_DAYS,
    };

    fn plan_for(part: Part, stored: Stored, options: Options) -> Result<Fetch, CliError> {
        plan(vec![(part, Ok(stored))], options, TODAY).and_then(|mut p| p.remove(0).1)
    }

    fn days(start: Date, end: Date) -> Fetch {
        Fetch::Days { start, end }
    }

    fn assert_usage<T: std::fmt::Debug>(result: Result<T, CliError>, needle: &str) {
        match result {
            Err(error @ CliError::Usage(_)) => {
                assert!(error.to_string().contains(needle), "{error}");
            }
            other => panic!("expected a usage error containing {needle:?}, got {other:?}"),
        }
    }

    #[test]
    fn activity_ranges_are_split_into_chunks_oldest_first() {
        let d = |y, m, day| date(y, m, day);
        // Shorter than a chunk, and a single day: one request as before.
        assert_eq!(
            chunks(d(2026, 11, 29), TODAY, ACTIVITY_CHUNK_DAYS),
            [(d(2026, 11, 29), TODAY)]
        );
        assert_eq!(chunks(TODAY, TODAY, ACTIVITY_CHUNK_DAYS), [(TODAY, TODAY)]);
        // Exactly one chunk: 180 days, both ends included.
        let start = d(2026, 6, 10);
        assert_eq!(start.saturating_add(179.days()), TODAY);
        assert_eq!(chunks(start, TODAY, ACTIVITY_CHUNK_DAYS), [(start, TODAY)]);
        // One day more: a second chunk of one day, ending on today.
        assert_eq!(
            chunks(d(2026, 6, 9), TODAY, ACTIVITY_CHUNK_DAYS),
            [(d(2026, 6, 9), d(2026, 12, 5)), (TODAY, TODAY)]
        );
        // Consecutive, without gap or overlap.
        assert_eq!(
            chunks(d(2026, 1, 1), d(2026, 1, 10), 4),
            [
                (d(2026, 1, 1), d(2026, 1, 4)),
                (d(2026, 1, 5), d(2026, 1, 8)),
                (d(2026, 1, 9), d(2026, 1, 10)),
            ]
        );
        assert!(chunks(TODAY, d(2026, 12, 5), 4).is_empty());
        // 4,358 days: 24 full chunks and one of 38 days.
        let history = chunks(d(2015, 1, 1), TODAY, ACTIVITY_CHUNK_DAYS);
        assert_eq!(history.len(), 25);
        assert_eq!(history.first().unwrap().0, d(2015, 1, 1));
        assert_eq!(history.last().unwrap(), &(d(2026, 10, 30), TODAY));
        for pair in history.windows(2) {
            assert_eq!(pair[0].1.tomorrow().unwrap(), pair[1].0);
        }
    }

    #[test]
    fn every_part_by_default_and_named_ones_in_table_order() {
        assert_eq!(select(&[]).unwrap(), Part::ALL);
        assert_eq!(
            select(&names(&["workouts", "sleep", "workouts"])).unwrap(),
            [Part::Sleep, Part::Workouts]
        );
        assert_usage(
            select(&names(&["sleep", "steps"])),
            "unknown part \"steps\"; pass some of measurements, sleep, intraday, activity, \
             workouts",
        );
        assert_usage(select(&names(&[""])), "unknown part \"\"");
        assert_eq!(
            Part::ALL.map(Part::name),
            ["measurements", "sleep", "intraday", "activity", "workouts"]
        );
    }

    #[test]
    fn measurements_are_fetched_whole_whatever_is_stored() {
        for stored in [Stored::Missing, Stored::Newest(date(2026, 1, 1))] {
            assert_eq!(
                plan_for(Part::Measurements, stored, DEFAULT).unwrap(),
                Fetch::Everything
            );
        }
    }

    #[test]
    fn days_parts_refetch_the_last_days_through_today() {
        for part in [Part::Sleep, Part::Intraday] {
            assert_eq!(
                plan_for(part, Stored::Missing, DEFAULT).unwrap(),
                days(date(2026, 12, 4), TODAY)
            );
            assert_eq!(
                plan_for(part, Stored::Missing, options(None, 1)).unwrap(),
                days(TODAY, TODAY)
            );
            // --since only ever moves the start earlier.
            assert_eq!(
                plan_for(part, Stored::Missing, options(Some(date(2026, 11, 1)), 3)).unwrap(),
                days(date(2026, 11, 1), TODAY)
            );
            assert_eq!(
                plan_for(part, Stored::Missing, options(Some(date(2026, 12, 6)), 3)).unwrap(),
                days(date(2026, 12, 4), TODAY)
            );
        }
    }

    #[test]
    fn a_first_collection_run_starts_at_since() {
        for part in [Part::Activity, Part::Workouts] {
            assert_eq!(
                plan_for(part, Stored::Missing, options(Some(date(2026, 11, 1)), 3)).unwrap(),
                days(date(2026, 11, 1), TODAY)
            );
        }
    }

    #[test]
    fn later_collection_runs_refetch_the_overlap() {
        assert_eq!(
            plan_for(Part::Activity, Stored::Newest(date(2026, 12, 4)), DEFAULT).unwrap(),
            days(date(2026, 11, 27), TODAY)
        );
        // Synced without data: the last 7 days before today.
        assert_eq!(
            plan_for(Part::Workouts, Stored::Empty, DEFAULT).unwrap(),
            days(date(2026, 11, 29), TODAY)
        );
        // --days does not apply to collections.
        assert_eq!(
            plan_for(
                Part::Workouts,
                Stored::Newest(date(2026, 12, 4)),
                options(None, 30)
            )
            .unwrap(),
            days(date(2026, 11, 27), TODAY)
        );
    }

    #[test]
    fn since_moves_a_collection_start_earlier_but_never_later() {
        let stored = Stored::Newest(date(2026, 12, 1));
        assert_eq!(
            plan_for(Part::Activity, stored, options(Some(date(2026, 1, 1)), 3)).unwrap(),
            days(date(2026, 1, 1), TODAY)
        );
        assert_eq!(
            plan_for(Part::Activity, stored, options(Some(date(2026, 12, 3)), 3)).unwrap(),
            days(date(2026, 11, 24), TODAY)
        );
    }

    #[test]
    fn a_stored_day_in_the_future_still_covers_today() {
        assert_eq!(
            plan_for(Part::Workouts, Stored::Newest(date(2027, 6, 1)), DEFAULT).unwrap(),
            days(TODAY, TODAY)
        );
    }

    #[test]
    fn a_first_run_without_since_fails_only_that_part_when_others_can_run() {
        let planned = plan(
            vec![
                (Part::Measurements, Ok(Stored::Missing)),
                (Part::Activity, Ok(Stored::Missing)),
                (Part::Workouts, Ok(Stored::Newest(date(2026, 12, 1)))),
            ],
            DEFAULT,
            TODAY,
        )
        .unwrap();
        assert_eq!(planned[0].1.as_ref().unwrap(), &Fetch::Everything);
        assert_usage(
            planned[1]
                .1
                .as_ref()
                .map(|_| ())
                .map_err(|e| CliError::usage(e.to_string())),
            "nothing is stored yet for activity; pass --since YYYY-MM-DD",
        );
        assert!(planned[2].1.is_ok());
    }

    #[test]
    fn when_no_part_can_run_without_since_the_command_is_a_usage_error() {
        let result = plan(
            vec![
                (Part::Activity, Ok(Stored::Missing)),
                (Part::Workouts, Ok(Stored::Missing)),
            ],
            DEFAULT,
            TODAY,
        );
        assert_usage(
            result,
            "nothing is stored yet for activity, workouts; pass --since YYYY-MM-DD to say where \
             the first sync starts (--since 2026-11-06 fetches the last 30 days)",
        );
        // A part whose state could not be read is not a first run.
        let planned = plan(
            vec![
                (Part::Activity, Err(CliError::other("corrupt"))),
                (Part::Workouts, Ok(Stored::Missing)),
            ],
            DEFAULT,
            TODAY,
        )
        .unwrap();
        assert_eq!(planned[0].1.as_ref().unwrap_err().to_string(), "corrupt");
        assert_eq!(planned[1].1.as_ref().unwrap_err().exit_code(), 2);
    }

    #[test]
    fn options_are_checked_before_anything_else() {
        assert_usage(
            plan_for(
                Part::Sleep,
                Stored::Missing,
                options(Some(date(2026, 12, 7)), 3),
            ),
            "--since 2026-12-07 is in the future (today is 2026-12-06)",
        );
        assert!(plan_for(Part::Sleep, Stored::Missing, options(Some(TODAY), 3)).is_ok());
        assert_usage(
            plan_for(Part::Sleep, Stored::Missing, options(None, 0)),
            "--days 0 is out of range",
        );
        assert!(plan_for(Part::Sleep, Stored::Missing, options(None, MAX_DAYS)).is_ok());
        assert_usage(
            plan_for(Part::Sleep, Stored::Missing, options(None, MAX_DAYS + 1)),
            "--days 3661 is out of range",
        );
    }
}
