//! Turns the data commands' arguments into what to request. Pure: "today"
//! is passed in, and usage errors come out before anything is sent.

use jiff::civil::Date;
use jiff::{Timestamp, ToSpan as _};
use withings::DayRange;
use withings::models::{MeasureCategory, MeasureType, parse_types};

use crate::cli::Category;
use crate::error::CliError;

pub type Params = Vec<(String, String)>;

/// Without `--since`, a range that needs both ends starts this many days
/// before its last day (so it covers this many days and one more), as in
/// `ouraring`.
pub const DEFAULT_SPAN_DAYS: i64 = 7;
const DATA_FIELDS: &str = "data_fields";

/// A day range as typed: either end may be missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Days {
    pub since: Option<Date>,
    pub until: Option<Date>,
}

impl Days {
    fn is_empty(self) -> bool {
        self.since.is_none() && self.until.is_none()
    }

    fn check_order(self) -> Result<(), CliError> {
        match (self.since, self.until) {
            (Some(since), Some(until)) if since > until => Err(CliError::usage(format!(
                "--since {since} is after --until {until}; pass a start day on or before the \
                 end day"
            ))),
            _ => Ok(()),
        }
    }

    /// Both ends: `until` defaults to `today`, `since` to
    /// [`DEFAULT_SPAN_DAYS`] days before `until`.
    pub fn resolve(self, today: Date) -> Result<DayRange, CliError> {
        let until = self.until.unwrap_or(today);
        let since = match self.since {
            Some(since) => since,
            None => until
                .checked_sub(DEFAULT_SPAN_DAYS.days())
                .map_err(|e| CliError::usage(format!("--until {until} is too early ({e})")))?,
        };
        Days {
            since: Some(since),
            until: Some(until),
        }
        .check_order()?;
        Ok(DayRange::new(Some(since), Some(until)))
    }
}

fn lastupdate(unix: Option<i64>) -> Result<Option<Timestamp>, CliError> {
    unix.map(|unix| {
        Timestamp::from_second(unix).map_err(|_| {
            CliError::usage(format!(
                "--lastupdate {unix} is not a Unix time jiff supports; pass seconds since \
                 1970-01-01, such as 1794000000"
            ))
        })
    })
    .transpose()
}

/// What `measure` requests.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasurePlan {
    /// Open ends stay open: `measure` sends only the bounds given.
    pub days: DayRange,
    pub lastupdate: Option<Timestamp>,
    /// `None` for every type.
    pub types: Option<Vec<MeasureType>>,
    /// `None` for both categories.
    pub category: Option<MeasureCategory>,
}

pub fn plan_measure(
    types: &str,
    all: bool,
    category: Category,
    days: Days,
    unix_lastupdate: Option<i64>,
) -> Result<MeasurePlan, CliError> {
    days.check_order()?;
    let types = if all {
        None
    } else {
        Some(parse_types(types).map_err(|e| CliError::usage(format!("--types: {e}")))?)
    };
    let category = match category {
        Category::Real => Some(MeasureCategory::Real),
        Category::Goal => Some(MeasureCategory::Goal),
        Category::All => None,
    };
    Ok(MeasurePlan {
        days: DayRange::new(days.since, days.until),
        lastupdate: lastupdate(unix_lastupdate)?,
        types,
        category,
    })
}

/// The paged daily services, printed as received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daily {
    Activity,
    Sleep,
    Workouts,
}

impl Daily {
    /// The service, the action and the array of the body that holds the
    /// items; the same as the library's `Client::activity`,
    /// `Client::sleep_summaries` and `Client::workouts`.
    pub fn endpoint(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Activity => ("v2/measure", "getactivity", "activities"),
            Self::Sleep => ("v2/sleep", "getsummary", "series"),
            Self::Workouts => ("v2/measure", "getworkouts", "series"),
        }
    }
}

/// One paged listing through `Raw::list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPlan {
    pub service: &'static str,
    pub action: &'static str,
    pub list_key: &'static str,
    pub params: Params,
}

/// Plans `activity`, `sleep` or `workouts`: both days are always sent
/// (Withings fails these requests otherwise), except when only
/// `--lastupdate` is given, which is sent alone.
pub fn plan_daily(
    daily: Daily,
    days: Days,
    unix_lastupdate: Option<i64>,
    fields: Option<&str>,
    today: Date,
) -> Result<ListPlan, CliError> {
    let lastupdate = lastupdate(unix_lastupdate)?;
    let range = if lastupdate.is_some() && days.is_empty() {
        DayRange::default()
    } else {
        days.resolve(today)?
    };
    let mut params = range.ymd_params(lastupdate, today);
    if let Some(fields) = fields {
        params.push((DATA_FIELDS.to_owned(), fields.to_owned()));
    }
    let (service, action, list_key) = daily.endpoint();
    Ok(ListPlan {
        service,
        action,
        list_key,
        params,
    })
}

/// Plans `raw <service> <action> [key=value ...]`. Slashes around the
/// service are dropped, as the CLI always did (`/v2/sleep` is `v2/sleep`);
/// the library checks the rest.
pub fn plan_raw(service: &str, params: &[String]) -> Result<(String, Params), CliError> {
    let params = params
        .iter()
        .map(|param| match param.split_once('=') {
            Some((key, value)) if !key.is_empty() => Ok((key.to_owned(), value.to_owned())),
            _ => Err(CliError::usage(format!(
                "parameter {param:?} is not `key=value`; write it like startdateymd=2026-11-01"
            ))),
        })
        .collect::<Result<Params, _>>()?;
    Ok((service.trim_matches('/').to_owned(), params))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const TODAY: Date = date(2026, 12, 6);

    fn days(since: Option<Date>, until: Option<Date>) -> Days {
        Days { since, until }
    }

    fn pairs(list: &[(&str, &str)]) -> Params {
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn assert_usage<T: std::fmt::Debug>(result: Result<T, CliError>, needle: &str) {
        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), 2, "{error}");
        assert!(error.to_string().contains(needle), "{error}");
    }

    #[test]
    fn a_range_defaults_to_today_and_seven_days_before() {
        assert_eq!(
            Days::default().resolve(TODAY).unwrap(),
            DayRange::new(Some(date(2026, 11, 29)), Some(TODAY))
        );
        assert_eq!(
            days(None, Some(date(2026, 11, 10))).resolve(TODAY).unwrap(),
            DayRange::new(Some(date(2026, 11, 3)), Some(date(2026, 11, 10)))
        );
        assert_eq!(
            days(Some(date(2026, 11, 1)), None).resolve(TODAY).unwrap(),
            DayRange::new(Some(date(2026, 11, 1)), Some(TODAY))
        );
    }

    #[test]
    fn since_after_until_is_a_usage_error() {
        assert_usage(
            days(Some(date(2026, 11, 5)), Some(date(2026, 11, 4))).resolve(TODAY),
            "--since 2026-11-05 is after --until 2026-11-04",
        );
        assert_usage(
            days(Some(date(2026, 12, 7)), None).resolve(TODAY),
            "is after",
        );
        assert!(
            days(Some(date(2026, 11, 4)), Some(date(2026, 11, 4)))
                .resolve(TODAY)
                .is_ok()
        );
        assert_usage(
            plan_measure(
                "weight",
                false,
                Category::Real,
                days(Some(date(2026, 11, 5)), Some(date(2026, 11, 4))),
                None,
            ),
            "is after",
        );
    }

    #[test]
    fn daily_lists_send_both_days_then_lastupdate_then_fields() {
        let plan = plan_daily(
            Daily::Activity,
            Days::default(),
            Some(1_794_000_000),
            Some("steps"),
            TODAY,
        )
        .unwrap();
        assert_eq!(
            plan,
            ListPlan {
                service: "v2/measure",
                action: "getactivity",
                list_key: "activities",
                params: pairs(&[("lastupdate", "1794000000"), ("data_fields", "steps")]),
            }
        );
        let plan = plan_daily(Daily::Sleep, Days::default(), None, None, TODAY).unwrap();
        assert_eq!(
            (plan.service, plan.action, plan.list_key),
            ("v2/sleep", "getsummary", "series")
        );
        assert_eq!(
            plan.params,
            pairs(&[("startdateymd", "2026-11-29"), ("enddateymd", "2026-12-06")])
        );
        let plan = plan_daily(
            Daily::Workouts,
            days(Some(date(2026, 11, 1)), None),
            Some(1_794_000_000),
            None,
            TODAY,
        )
        .unwrap();
        assert_eq!(plan.list_key, "series");
        assert_eq!(
            plan.params,
            pairs(&[
                ("startdateymd", "2026-11-01"),
                ("enddateymd", "2026-12-06"),
                ("lastupdate", "1794000000")
            ])
        );
    }

    #[test]
    fn measure_keeps_open_ends_open() {
        let plan = plan_measure("weight", false, Category::Real, Days::default(), None).unwrap();
        assert_eq!(
            plan,
            MeasurePlan {
                days: DayRange::default(),
                lastupdate: None,
                types: Some(vec![MeasureType::Weight]),
                category: Some(MeasureCategory::Real),
            }
        );
        let plan = plan_measure(
            "ignored",
            true,
            Category::All,
            days(None, Some(date(2026, 11, 3))),
            Some(5),
        )
        .unwrap();
        assert_eq!(plan.days, DayRange::new(None, Some(date(2026, 11, 3))));
        assert_eq!((plan.types, plan.category), (None, None));
        assert_eq!(plan.lastupdate, Some(Timestamp::from_second(5).unwrap()));
        let goal =
            plan_measure("1, fat_ratio", false, Category::Goal, Days::default(), None).unwrap();
        assert_eq!(
            goal.types,
            Some(vec![MeasureType::Weight, MeasureType::FatRatio])
        );
        assert_eq!(goal.category, Some(MeasureCategory::Goal));
    }

    #[test]
    fn unknown_type_names_and_impossible_times_are_usage_errors() {
        assert_usage(
            plan_measure(
                "weight,wieght",
                false,
                Category::Real,
                Days::default(),
                None,
            ),
            "wieght",
        );
        assert_usage(
            plan_measure(
                "weight",
                false,
                Category::Real,
                Days::default(),
                Some(i64::MAX),
            ),
            "--lastupdate",
        );
    }

    #[test]
    fn raw_takes_key_value_pairs_and_trims_slashes() {
        assert_eq!(
            plan_raw("/v2/sleep/", &["a=b=c".to_owned(), "empty=".to_owned()]).unwrap(),
            ("v2/sleep".to_owned(), pairs(&[("a", "b=c"), ("empty", "")]))
        );
        assert_usage(
            plan_raw("measure", &["oops".to_owned()]),
            "\"oops\" is not `key=value`",
        );
        assert_usage(plan_raw("measure", &["=x".to_owned()]), "key=value");
    }
}
