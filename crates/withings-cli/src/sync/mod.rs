//! `sync`: keep a local copy of the user's Withings data as JSON Lines.
//!
//! The run: select the parts ([`plan::select`]), lock the directory
//! ([`store::OutDir::open`]), read what `activity` and `workouts` stored,
//! plan each part ([`plan::plan`]), then fetch and write one part at a time.
//! `measurements.jsonl`, `sleep/<day>.jsonl` and `intraday/<day>.jsonl`
//! hold exactly what `measure --all --category all`, `sleep-detail` and
//! `intraday` print with `-f jsonl` (the rows come from the same functions
//! in [`crate::data`]). Every file is replaced atomically and only when its
//! bytes change.

pub mod merge;
pub mod plan;
pub mod store;

use std::fmt;
use std::io::Write;
use std::path::Path;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;
use withings::{Client, DayRange, PerDay};

use crate::cli::Category;
use crate::data;
use crate::error::CliError;
use crate::output;
use crate::plan::{Daily, Days, plan_daily, plan_measure};
use merge::{ActivityCounts, ActivityLine, LineError, WorkoutCounts, WorkoutLine};
use plan::{Fetch, Options, Part, Planned, Stored};
use store::OutDir;

/// Locks `dir` for this run (creating it if needed).
pub fn open(dir: &Path) -> Result<OutDir, CliError> {
    let day_dirs: Vec<&str> = Part::ALL
        .into_iter()
        .filter(|part| part.is_daily())
        .map(Part::name)
        .collect();
    OutDir::open(dir, &day_dirs)
}

/// Reads what is stored for the collection parts and plans every part. A
/// part whose file cannot be read gets its error instead.
pub fn prepare(
    out: &OutDir,
    parts: &[Part],
    options: Options,
    today: Date,
) -> Result<Planned, CliError> {
    let states = parts
        .iter()
        .map(|&part| (part, read_state(out, part)))
        .collect();
    plan::plan(states, options, today)
}

/// The stored state of a collection part; the other parts do not resume
/// from what they stored, so theirs is never read (and reported as
/// `Missing`, which their plan ignores).
fn read_state(out: &OutDir, part: Part) -> Result<Stored, CliError> {
    if !part.is_collection() {
        return Ok(Stored::Missing);
    }
    let file = out.data_file(part.name());
    let Some(text) = store::read_text(&file)? else {
        return Ok(Stored::Missing);
    };
    let newest = match part {
        Part::Workouts => merge::parse_workouts(&text).map(|w| merge::newest_workout_day(&w)),
        _ => merge::parse_activity(&text).map(|a| merge::newest_activity_day(&a)),
    }
    .map_err(|e| corrupt(&file, &e))?;
    Ok(newest.map_or(Stored::Empty, Stored::Newest))
}

fn corrupt(file: &Path, error: &LineError) -> CliError {
    CliError::other(format!(
        "{} line {}: {}; the file was left as it is: fix or delete that line, or move the \
         file away and sync again with --since",
        file.display(),
        error.line,
        error.reason
    ))
}

/// What a successful part did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Summary {
    Measurements { groups: usize, written: bool },
    Days(DayCounts),
    Activity(ActivityCounts),
    Workouts(WorkoutCounts),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct DayCounts {
    fetched: usize,
    written: usize,
    unchanged: usize,
    without_data: usize,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Measurements { groups, written } => write!(
                f,
                "{groups} groups, file {}",
                if *written { "written" } else { "unchanged" }
            ),
            Self::Days(c) => write!(
                f,
                "{} days fetched, {} written, {} unchanged, {} without data",
                c.fetched, c.written, c.unchanged, c.without_data
            ),
            Self::Activity(c) => write!(
                f,
                "{} fetched, {} new, {} updated, {} removed, {} total",
                c.fetched, c.new, c.updated, c.removed, c.total
            ),
            Self::Workouts(c) => write!(
                f,
                "{} fetched, {} new, {} updated, {} total",
                c.fetched, c.new, c.updated, c.total
            ),
        }
    }
}

/// Why a part failed, and for a day-by-day part, where.
struct Failure {
    error: CliError,
    /// `on 2026-12-05, after writing 2 days`.
    at: Option<String>,
}

impl From<CliError> for Failure {
    fn from(error: CliError) -> Self {
        Self { error, at: None }
    }
}

impl From<withings::Error> for Failure {
    fn from(error: withings::Error) -> Self {
        CliError::from(error).into()
    }
}

/// "Today" and the zone the days are counted in.
#[derive(Debug, Clone, Copy)]
pub struct Clock<'a> {
    pub today: Date,
    pub tz: &'a TimeZone,
}

/// Fetches and stores every planned part, reporting each on `stderr`.
/// One part failing does not stop the others, except when continuing
/// cannot help: Withings' rate limit, or a login that is missing or
/// rejected.
pub async fn run(
    client: &Client,
    out: &OutDir,
    planned: Planned,
    clock: Clock<'_>,
    quiet: bool,
    stderr: &mut dyn Write,
) -> Result<(), CliError> {
    let total = planned.len();
    let mut failed: Vec<&str> = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    let mut stopped_by: Option<&str> = None;
    for (part, fetch) in planned {
        let name = part.name();
        if stopped_by.is_some() {
            skipped.push(name);
            continue;
        }
        let result = match fetch {
            Ok(fetch) => sync_part(client, out, part, fetch, clock).await,
            Err(error) => Err(error.into()),
        };
        match result {
            Ok(summary) => {
                if !quiet {
                    let _ = writeln!(stderr, "withings: {name}: {summary}");
                }
            }
            Err(Failure { error, at }) => {
                let at = at.map(|at| format!(" {at}")).unwrap_or_default();
                let _ = writeln!(stderr, "withings: {name}: failed{at}: {error}");
                failed.push(name);
                if stops_the_run(&error) {
                    stopped_by = Some(name);
                }
            }
        }
    }
    let dir = out.root().display();
    if let Some(name) = stopped_by {
        return Err(CliError::other(format!(
            "stopped after {name} failed, since the other parts would fail the same way; \
             {} of {total} parts synced into {dir}, not attempted: {}",
            total - failed.len() - skipped.len(),
            if skipped.is_empty() {
                "none".to_owned()
            } else {
                skipped.join(", ")
            }
        )));
    }
    if !failed.is_empty() {
        return Err(CliError::other(format!(
            "{} of {total} parts failed ({}); their files were left as they were (days written \
             before a failure stay), the others are synced into {dir}",
            failed.len(),
            failed.join(", ")
        )));
    }
    if !quiet {
        let _ = writeln!(stderr, "withings: synced {} into {dir}", part_count(total));
    }
    Ok(())
}

/// "1 part", "2 parts".
fn part_count(n: usize) -> String {
    if n == 1 {
        "1 part".to_owned()
    } else {
        format!("{n} parts")
    }
}

fn stops_the_run(error: &CliError) -> bool {
    matches!(
        error,
        CliError::Withings(
            withings::Error::RateLimited { .. }
                | withings::Error::ReauthRequired { .. }
                | withings::Error::Unauthorized { .. }
        )
    )
}

async fn sync_part(
    client: &Client,
    out: &OutDir,
    part: Part,
    fetch: Fetch,
    clock: Clock<'_>,
) -> Result<Summary, Failure> {
    let (start, end) = match fetch {
        Fetch::Everything => return Ok(sync_measurements(client, out, clock.tz).await?),
        Fetch::Days { start, end } => (start, end),
    };
    let days = DayRange::new(Some(start), Some(end));
    let Clock { today, tz } = clock;
    match part {
        Part::Sleep => {
            let per_day = data::sleep_days(client, days, None, today, tz);
            sync_days(out, part, per_day, |segments| {
                data::sleep_rows(segments, tz)
            })
            .await
        }
        Part::Intraday => {
            let per_day = data::intraday_days(client, days, None, today, tz);
            sync_days(out, part, per_day, |entries| {
                Ok(data::intraday_rows(&entries, tz))
            })
            .await
        }
        Part::Activity => sync_activity(client, out, start, end, today).await,
        Part::Workouts => Ok(sync_workouts(client, out, start, end, today).await?),
        Part::Measurements => Err(CliError::other(
            "internal error: measurements were planned by day; report this",
        )
        .into()),
    }
}

/// `measure --all --category all`, replacing the file. An empty history is
/// an error: Withings never loses a whole history, so the previous file is
/// worth more than an empty one.
async fn sync_measurements(
    client: &Client,
    out: &OutDir,
    tz: &TimeZone,
) -> Result<Summary, CliError> {
    let plan = plan_measure("", true, Category::All, Days::default(), None)?;
    let rows = data::measure_rows(client, &plan, tz).await?;
    let file = out.data_file(Part::Measurements.name());
    if rows.is_empty() {
        return Err(CliError::other(format!(
            "Withings returned no measure group at all, so {} was kept as it was; if it \
             persists, check the account in the Withings app, or leave measurements out \
             with --only",
            file.display()
        )));
    }
    let groups = rows.len();
    let written = store::replace_if_changed(&file, &output::jsonl_bytes(rows)?)?;
    Ok(Summary::Measurements { groups, written })
}

/// One request per day; each day's file is written before the next day is
/// fetched, so an interrupted backfill keeps the days it finished. A day
/// without data leaves its file (if any) alone.
async fn sync_days<T>(
    out: &OutDir,
    part: Part,
    mut per_day: PerDay<T>,
    rows: impl Fn(Vec<T>) -> Result<Vec<Value>, CliError>,
) -> Result<Summary, Failure> {
    let mut counts = DayCounts::default();
    loop {
        let next = per_day.remaining().next().map(|window| window.day);
        let failed_at = |error: CliError, counts: &DayCounts| Failure {
            error,
            at: next.map(|day| {
                let done = counts.written + counts.unchanged;
                if done == 0 {
                    format!("on {day}")
                } else {
                    format!("on {day}, after storing {done} earlier days")
                }
            }),
        };
        let day = match per_day.next_day().await {
            Ok(Some(day)) => day,
            Ok(None) => break,
            Err(error) => return Err(failed_at(error.into(), &counts)),
        };
        counts.fetched += 1;
        let date = day.window().day;
        let result = rows(day.into_items()).and_then(|rows| {
            if rows.is_empty() {
                return Ok(None);
            }
            let bytes = output::jsonl_bytes(rows)?;
            out.create_day_dir(part.name())?;
            store::replace_if_changed(&out.day_file(part.name(), date), &bytes).map(Some)
        });
        match result {
            Ok(None) => counts.without_data += 1,
            Ok(Some(true)) => counts.written += 1,
            Ok(Some(false)) => counts.unchanged += 1,
            Err(error) => return Err(failed_at(error, &counts)),
        }
    }
    Ok(Summary::Days(counts))
}

/// Every item of the requested days, exactly as received.
async fn fetch_items(
    client: &Client,
    daily: Daily,
    start: Date,
    end: Date,
    today: Date,
) -> Result<Vec<Value>, CliError> {
    let days = Days {
        since: Some(start),
        until: Some(end),
    };
    let plan = plan_daily(daily, days, None, None, today)?;
    let mut pages = data::list_pages(client, &plan);
    let mut items = Vec::new();
    while let Some(page) = pages.next_page().await? {
        items.extend(page.into_items());
    }
    Ok(items)
}

async fn sync_activity(
    client: &Client,
    out: &OutDir,
    start: Date,
    end: Date,
    today: Date,
) -> Result<Summary, Failure> {
    // Every window is fetched before anything is merged, so a failure in
    // any of them leaves the file as it was.
    let mut items = Vec::new();
    for (first, last) in plan::chunks(start, end, plan::ACTIVITY_CHUNK_DAYS) {
        let window = fetch_items(client, Daily::Activity, first, last, today)
            .await
            .map_err(|error| Failure {
                error,
                at: Some(format!("on {first}..{last}")),
            })?;
        items.extend(window);
    }
    let fetched = items
        .iter()
        .map(|item| {
            ActivityLine::from_fetched(item).map_err(|r| invalid_response(Part::Activity, &r))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let file = out.data_file(Part::Activity.name());
    let text = store::read_text(&file)?.unwrap_or_default();
    let stored = merge::parse_activity(&text).map_err(|e| corrupt(&file, &e))?;
    let (merged, counts) = merge::merge_activity(stored, fetched, start, end);
    store::replace_if_changed(&file, &merge::render_activity(&merged))?;
    Ok(Summary::Activity(counts))
}

async fn sync_workouts(
    client: &Client,
    out: &OutDir,
    start: Date,
    end: Date,
    today: Date,
) -> Result<Summary, CliError> {
    let fetched = fetch_items(client, Daily::Workouts, start, end, today)
        .await?
        .iter()
        .map(|item| {
            WorkoutLine::from_fetched(item).map_err(|r| invalid_response(Part::Workouts, &r))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let file = out.data_file(Part::Workouts.name());
    let text = store::read_text(&file)?.unwrap_or_default();
    let stored = merge::parse_workouts(&text).map_err(|e| corrupt(&file, &e))?;
    let (merged, counts) = merge::merge_workouts(stored, fetched);
    store::replace_if_changed(&file, &merge::render_workouts(&merged))?;
    Ok(Summary::Workouts(counts))
}

fn invalid_response(part: Part, reason: &str) -> CliError {
    CliError::other(format!(
        "Withings sent {reason} for {}; nothing was written for it, report this if it persists",
        part.name()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_parts_in_the_singular_and_plural() {
        assert_eq!(part_count(1), "1 part");
        assert_eq!(part_count(5), "5 parts");
    }

    #[test]
    fn summaries_read_like_ouraring_s() {
        assert_eq!(
            Summary::Measurements {
                groups: 3043,
                written: true
            }
            .to_string(),
            "3043 groups, file written"
        );
        assert_eq!(
            Summary::Days(DayCounts {
                fetched: 3,
                written: 1,
                unchanged: 1,
                without_data: 1
            })
            .to_string(),
            "3 days fetched, 1 written, 1 unchanged, 1 without data"
        );
    }
}
