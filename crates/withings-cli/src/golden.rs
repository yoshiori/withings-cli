//! Golden files pinning this (pre-library) implementation's output.
//!
//! For every directory in `tests/golden/`, `input.json` holds a command line
//! (`args`, without `-f`) and the response bodies Withings would send for it
//! (`bodies`, in request order). This test feeds the bodies through the same
//! pure functions and glue `main` uses, in the time zone of Asia/Tokyo
//! (+09:00, which has had no daylight saving time since 1951), and compares:
//!
//! - `requests.json`: the service and the exact form of every request the
//!   command sends (one per body);
//! - `jsonl.out`, `json.out`, `table.out`: the exact stdout for `-f jsonl`,
//!   `-f json` and `-f table`.
//!
//! `UPDATE_GOLDEN=1 cargo test -p withings-cli golden` writes them instead.

use std::path::{Path, PathBuf};

use chrono::{FixedOffset, NaiveDate, TimeDelta};
use clap::Parser as _;
use serde_json::{Value, json};

use crate::api::page_items;
use crate::output::{Format, render};
use crate::params::{Params, Range, day_windows, parse_pairs, timestamp_params, ymd_params};
use crate::{Category, Cli, Command, DayArgs, SLEEP_DAY_START, SeriesArgs, intraday, measure};

/// Only used to fill an open end; every golden command gives its days or
/// sends only `lastupdate`.
const TODAY: (i32, u32, u32) = (2026, 11, 30);

fn tokyo() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).unwrap()
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(TODAY.0, TODAY.1, TODAY.2).unwrap()
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// One request: the service and the form, `action` first, as `api::Client`
/// sends it.
fn request(service: &str, action: &str, params: &Params) -> Value {
    let mut form = vec![json!(["action", action])];
    form.extend(params.iter().map(|(k, v)| json!([k, v])));
    json!({"service": service, "form": form})
}

/// The requests and collected items of a paged call (`api::Client::call_all`).
fn paged(
    service: &str,
    action: &str,
    params: &Params,
    list_key: &str,
    bodies: &[Value],
) -> (Vec<Value>, Vec<Value>) {
    let mut requests = Vec::new();
    let mut items = Vec::new();
    let mut offset = None;
    for (i, body) in bodies.iter().enumerate() {
        let mut page_params = params.clone();
        if let Some(offset) = offset {
            page_params.push(("offset".to_string(), format!("{offset}")));
        }
        requests.push(request(service, action, &page_params));
        let (page, next) = page_items(body, list_key);
        items.extend(page);
        match next {
            Some(next) => offset = Some(next),
            None => {
                assert_eq!(
                    i + 1,
                    bodies.len(),
                    "{list_key}: bodies after the last page"
                );
                return (requests, items);
            }
        }
    }
    panic!("{list_key}: the last body still announces more pages");
}

/// The requests of `main::per_day`, one per day window.
fn per_day(
    service: &str,
    action: &str,
    args: &DayArgs,
    day_start: TimeDelta,
    bodies: &[Value],
) -> Vec<Value> {
    let range = Range {
        since: args.since,
        until: args.until,
        lastupdate: None,
    };
    let windows = day_windows(&range, today(), &tokyo(), day_start);
    assert_eq!(windows.len(), bodies.len(), "one body per day");
    windows
        .into_iter()
        .map(|(start, end)| {
            let mut params = vec![
                ("startdate".to_string(), start.to_string()),
                ("enddate".to_string(), end.to_string()),
            ];
            if let Some(fields) = &args.fields {
                params.push(("data_fields".into(), fields.clone()));
            }
            request(service, action, &params)
        })
        .collect()
}

fn series(
    service: &str,
    action: &str,
    list_key: &str,
    args: &SeriesArgs,
    bodies: &[Value],
) -> (Vec<Value>, Vec<Value>) {
    let mut params = ymd_params(&args.range.range(), today());
    if let Some(fields) = &args.fields {
        params.push(("data_fields".into(), fields.clone()));
    }
    paged(service, action, &params, list_key, bodies)
}

/// The requests and printed items of `args` given `bodies`, as `main` does it.
fn run(args: &[String], bodies: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let cli =
        Cli::try_parse_from(std::iter::once("withings".to_string()).chain(args.iter().cloned()))
            .unwrap();
    match cli.command {
        Command::Auth { .. } => panic!("auth has no golden"),
        Command::Measure {
            types,
            all,
            category,
            range,
        } => {
            let mut params = timestamp_params(&range.range(), &tokyo());
            if !all {
                let ids: Vec<String> = measure::parse_types(&types)
                    .unwrap()
                    .iter()
                    .map(i64::to_string)
                    .collect();
                params.push(("meastypes".into(), ids.join(",")));
            }
            match category {
                Category::Real => params.push(("category".into(), "1".into())),
                Category::Goal => params.push(("category".into(), "2".into())),
                Category::All => {}
            }
            let (requests, groups) = paged("measure", "getmeas", &params, "measuregrps", bodies);
            let groups: Vec<measure::MeasureGroup> = groups
                .into_iter()
                .map(|g| serde_json::from_value(g).unwrap())
                .collect();
            let items = measure::to_records(&groups, &tokyo())
                .iter()
                .map(|r| serde_json::to_value(r).unwrap())
                .collect();
            (requests, items)
        }
        Command::Activity(args) => series("v2/measure", "getactivity", "activities", &args, bodies),
        Command::Sleep(args) => series("v2/sleep", "getsummary", "series", &args, bodies),
        Command::Workouts(args) => series("v2/measure", "getworkouts", "series", &args, bodies),
        Command::SleepDetail(args) => {
            let requests = per_day("v2/sleep", "get", &args, SLEEP_DAY_START, bodies);
            let items: Vec<Value> = bodies
                .iter()
                .flat_map(|b| {
                    b.get("series")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            (
                requests,
                crate::sleep_detail::segments(&items, &tokyo()).unwrap(),
            )
        }
        Command::Intraday(args) => {
            let requests = per_day(
                "v2/measure",
                "getintradayactivity",
                &args,
                TimeDelta::zero(),
                bodies,
            );
            let mut rows = Vec::new();
            for body in bodies {
                rows.extend(intraday::rows(body, &tokyo()).unwrap());
            }
            (requests, rows)
        }
        Command::Raw {
            service,
            action,
            params,
        } => {
            assert_eq!(bodies.len(), 1, "raw sends one request");
            let requests = vec![request(
                service.trim_matches('/'),
                &action,
                &parse_pairs(&params).unwrap(),
            )];
            (requests, vec![bodies[0].clone()])
        }
    }
}

fn check(path: &Path, actual: &str, update: bool) -> bool {
    if update {
        std::fs::write(path, actual).unwrap();
        return true;
    }
    let expected = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}; run with UPDATE_GOLDEN=1", path.display()));
    if expected != actual {
        eprintln!("{} differs:\n{actual}", path.display());
        return false;
    }
    true
}

#[test]
fn golden_files_match_this_implementation() {
    let update = std::env::var_os("UPDATE_GOLDEN").is_some();
    let mut cases: Vec<PathBuf> = std::fs::read_dir(golden_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("input.json").is_file())
        .collect();
    cases.sort();
    assert!(cases.len() >= 11, "{cases:?}");
    let mut ok = true;
    for case in cases {
        let input: Value =
            serde_json::from_str(&std::fs::read_to_string(case.join("input.json")).unwrap())
                .unwrap();
        let args: Vec<String> = input["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_owned())
            .collect();
        let bodies = input["bodies"].as_array().unwrap();
        let (requests, items) = run(&args, bodies);
        let requests = format!("{}\n", serde_json::to_string_pretty(&requests).unwrap());
        ok &= check(&case.join("requests.json"), &requests, update);
        for (format, name) in [
            (Format::Jsonl, "jsonl.out"),
            (Format::Json, "json.out"),
            (Format::Table, "table.out"),
        ] {
            ok &= check(&case.join(name), &render(&items, format), update);
        }
    }
    assert!(ok, "golden files differ; see above");
}
