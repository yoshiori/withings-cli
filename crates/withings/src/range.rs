//! Days and their translation into Withings' two date conventions.
//!
//! - `measure getmeas` (v1), `v2/sleep get` and `v2/measure
//!   getintradayactivity` take Unix `startdate` / `enddate`, so a day becomes
//!   the instants of that day in a time zone.
//! - The other v2 services take `startdateymd` / `enddateymd` and fail (HTTP
//!   501 or 503, or "Missing params") unless both are present, so a missing
//!   end becomes `today` and a missing start covers [`DEFAULT_SPAN_DAYS`].
//!
//! Nothing here reads the clock or the system time zone: `today` and the
//! time zone are always arguments.

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Timestamp, ToSpan};

/// Days covered when only one end of a [`DayRange`] (or neither) is given,
/// for the services that need both ends.
pub const DEFAULT_SPAN_DAYS: i64 = 7;

/// Where a day of `v2/sleep get` starts relative to its midnight: a sleep
/// day is the night that ends on it, from noon the day before to noon, so a
/// night is never split across two days.
pub const SLEEP_DAY_START: SignedDuration = SignedDuration::from_hours(-12);

/// Request parameters in the order they are sent.
pub(crate) type Params = Vec<(String, String)>;

/// A range of days, both ends inclusive, either end optional.
///
/// The days are civil dates; a [`TimeZone`] turns them into instants where a
/// service needs Unix times. What an open end means depends on the service:
/// `measure getmeas` sends no bound for it, and the services that need both
/// ends fill them as [`days`](Self::days) describes.
///
/// ```
/// use withings::DayRange;
/// use withings::jiff::civil::date;
///
/// let week = DayRange::new(Some(date(2026, 11, 1)), Some(date(2026, 11, 7)));
/// assert_eq!(week.days(date(2026, 12, 6)), (date(2026, 11, 1), date(2026, 11, 7)));
/// // An open start covers seven days up to the end.
/// let until = DayRange::new(None, Some(date(2026, 11, 10)));
/// assert_eq!(until.days(date(2026, 12, 6)), (date(2026, 11, 4), date(2026, 11, 10)));
/// ```
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DayRange {
    since: Option<Date>,
    until: Option<Date>,
}

impl DayRange {
    /// A range from `since` through `until`, both inclusive; `None` leaves
    /// that end open.
    pub fn new(since: Option<Date>, until: Option<Date>) -> Self {
        Self { since, until }
    }

    /// The first day, if given.
    pub fn since(&self) -> Option<Date> {
        self.since
    }

    /// The last day (inclusive), if given.
    pub fn until(&self) -> Option<Date> {
        self.until
    }

    /// Whether neither end is given.
    pub fn is_open(&self) -> bool {
        self.since.is_none() && self.until.is_none()
    }

    /// The first and last day: a missing end is `today`, and a missing start
    /// makes the range [`DEFAULT_SPAN_DAYS`] long. A start after the end is
    /// returned as is (the range holds no day).
    pub fn days(&self, today: Date) -> (Date, Date) {
        let until = self.until.unwrap_or(today);
        let since = self
            .since
            .unwrap_or_else(|| until.saturating_sub((DEFAULT_SPAN_DAYS - 1).days()));
        (since, until)
    }

    /// The day parameters of the paged v2 services that take days
    /// (`v2/measure getactivity` and `getworkouts`, `v2/sleep getsummary`),
    /// exactly as [`DailyRequest`](crate::DailyRequest) sends them:
    /// `startdateymd` and `enddateymd` from [`days`](Self::days), then
    /// `lastupdate` (Unix seconds) if given. With `lastupdate` and an
    /// [open](Self::is_open) range, only `lastupdate` is sent: Withings
    /// documents it as the alternative to the dates.
    ///
    /// For building a [`Raw`](crate::Raw) request that must send the same form
    /// as the typed call, such as to print the items exactly as received.
    ///
    /// ```
    /// use withings::DayRange;
    /// use withings::jiff::{Timestamp, civil::date};
    ///
    /// let today = date(2026, 11, 17);
    /// let since = DayRange::new(Some(date(2026, 11, 1)), None);
    /// assert_eq!(
    ///     since.ymd_params(None, today),
    ///     [
    ///         ("startdateymd".to_owned(), "2026-11-01".to_owned()),
    ///         ("enddateymd".to_owned(), "2026-11-17".to_owned()),
    ///     ]
    /// );
    /// let lastupdate = Timestamp::from_second(1_794_870_000).unwrap();
    /// assert_eq!(
    ///     DayRange::default().ymd_params(Some(lastupdate), today),
    ///     [("lastupdate".to_owned(), "1794870000".to_owned())]
    /// );
    /// ```
    pub fn ymd_params(&self, lastupdate: Option<Timestamp>, today: Date) -> Vec<(String, String)> {
        ymd_params(self, lastupdate, today)
    }

    /// One window per day of [`days`](Self::days): day D starts at D 00:00
    /// plus `day_start` in `tz` and ends one second before the next day
    /// starts, so the windows of consecutive days neither overlap nor leave a
    /// gap. Pass [`SignedDuration::ZERO`] for calendar days and
    /// [`SLEEP_DAY_START`] for sleep days.
    ///
    /// A day whose start or end does not exist in `tz` (it falls in a
    /// daylight-saving gap) is left out; at a repeated hour the earlier
    /// instant is used.
    pub fn day_windows(
        &self,
        today: Date,
        tz: &TimeZone,
        day_start: SignedDuration,
    ) -> Vec<DayWindow> {
        let start_of = |day: Date| {
            day.to_datetime(Time::midnight())
                .checked_add(day_start)
                .ok()
                .and_then(|local| earliest(tz, local))
        };
        let (since, until) = self.days(today);
        let mut windows = Vec::new();
        let mut day = since;
        while day <= until {
            let next = day.tomorrow().ok();
            if let (Some(start), Some(next_start)) = (start_of(day), next.and_then(start_of)) {
                windows.push(DayWindow {
                    day,
                    start,
                    end: next_start - SignedDuration::from_secs(1),
                });
            }
            match next {
                Some(next) => day = next,
                None => break,
            }
        }
        windows
    }
}

/// The instants of one day, as [`DayRange::day_windows`] returns them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DayWindow {
    /// The day.
    pub day: Date,
    /// The first second of the day.
    pub start: Timestamp,
    /// The last second of the day (inclusive).
    pub end: Timestamp,
}

/// The earliest instant of a local date-time, or `None` if it falls in a gap.
fn earliest(tz: &TimeZone, local: DateTime) -> Option<Timestamp> {
    let ambiguous = tz.to_ambiguous_timestamp(local);
    match ambiguous.offset() {
        AmbiguousOffset::Gap { .. } => None,
        AmbiguousOffset::Unambiguous { .. } | AmbiguousOffset::Fold { .. } => {
            ambiguous.earlier().ok()
        }
    }
}

/// `startdate` at the start of `since` and `enddate` at the end of `until`
/// (inclusive: one second before the next day starts) in `tz`, then
/// `lastupdate`. An open end sends no bound.
pub(crate) fn timestamp_params(
    range: &DayRange,
    lastupdate: Option<Timestamp>,
    tz: &TimeZone,
) -> Params {
    let start_of = |day: Date| earliest(tz, day.to_datetime(Time::midnight()));
    let mut params = Params::new();
    if let Some(start) = range.since.and_then(start_of) {
        params.push(("startdate".into(), start.as_second().to_string()));
    }
    if let Some(next_start) = range
        .until
        .and_then(|day| day.tomorrow().ok())
        .and_then(start_of)
    {
        params.push(("enddate".into(), (next_start.as_second() - 1).to_string()));
    }
    push_lastupdate(&mut params, lastupdate);
    params
}

/// `startdateymd` / `enddateymd` from [`DayRange::days`], then `lastupdate`.
/// With only `lastupdate` (no day given), no dates are sent: Withings
/// documents `lastupdate` as the alternative to the dates.
pub(crate) fn ymd_params(range: &DayRange, lastupdate: Option<Timestamp>, today: Date) -> Params {
    let mut params = Params::new();
    if !(lastupdate.is_some() && range.is_open()) {
        let (since, until) = range.days(today);
        params.push(("startdateymd".into(), since.to_string()));
        params.push(("enddateymd".into(), until.to_string()));
    }
    push_lastupdate(&mut params, lastupdate);
    params
}

fn push_lastupdate(params: &mut Params, lastupdate: Option<Timestamp>) {
    if let Some(lastupdate) = lastupdate {
        params.push(("lastupdate".into(), lastupdate.as_second().to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use jiff::tz::Offset;

    fn day(s: &str) -> Date {
        s.parse().unwrap()
    }

    fn tokyo() -> TimeZone {
        TimeZone::fixed(Offset::constant(9))
    }

    fn pairs(list: &[(&str, &str)]) -> Params {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn range(since: Option<&str>, until: Option<&str>) -> DayRange {
        DayRange::new(since.map(day), until.map(day))
    }

    fn unix(windows: &[DayWindow]) -> Vec<(i64, i64)> {
        windows
            .iter()
            .map(|w| (w.start.as_second(), w.end.as_second()))
            .collect()
    }

    #[test]
    fn timestamps_cover_whole_local_days() {
        let range = range(Some("2026-11-17"), Some("2026-11-17"));
        // 2026-11-17 00:00 and 2026-11-18 00:00 - 1s, +09:00
        assert_eq!(
            timestamp_params(&range, None, &tokyo()),
            pairs(&[("startdate", "1794841200"), ("enddate", "1794927599")])
        );
    }

    #[test]
    fn timestamps_send_only_the_given_ends_then_lastupdate() {
        let lastupdate = Some(Timestamp::from_second(1_794_870_000).unwrap());
        assert_eq!(
            timestamp_params(&range(None, Some("2026-11-17")), lastupdate, &tokyo()),
            pairs(&[("enddate", "1794927599"), ("lastupdate", "1794870000")])
        );
        assert_eq!(
            timestamp_params(&range(Some("2026-11-17"), None), None, &tokyo()),
            pairs(&[("startdate", "1794841200")])
        );
    }

    #[test]
    fn ymd_fills_the_missing_end_of_the_range() {
        // The v2 services answer "Missing params" (or 501) unless both dates are sent.
        let today = day("2026-11-17");
        assert_eq!(
            ymd_params(&range(Some("2026-11-01"), None), None, today),
            pairs(&[("startdateymd", "2026-11-01"), ("enddateymd", "2026-11-17")])
        );
        assert_eq!(
            ymd_params(&range(None, Some("2026-11-10")), None, today),
            pairs(&[("startdateymd", "2026-11-04"), ("enddateymd", "2026-11-10")])
        );
        assert_eq!(
            ymd_params(&DayRange::default(), None, today),
            pairs(&[("startdateymd", "2026-11-11"), ("enddateymd", "2026-11-17")])
        );
    }

    #[test]
    fn ymd_with_only_lastupdate_sends_just_that() {
        let lastupdate = Some(Timestamp::from_second(1_794_870_000).unwrap());
        assert_eq!(
            ymd_params(&DayRange::default(), lastupdate, day("2026-11-17")),
            pairs(&[("lastupdate", "1794870000")])
        );
        assert_eq!(
            timestamp_params(&DayRange::default(), None, &TimeZone::UTC),
            pairs(&[])
        );
    }

    #[test]
    fn the_public_ymd_params_are_what_daily_requests_send() {
        let today = day("2026-11-17");
        let lastupdate = Some(Timestamp::from_second(1_794_870_000).unwrap());
        for range in [
            DayRange::default(),
            range(Some("2026-11-01"), None),
            range(None, Some("2026-11-10")),
            range(Some("2026-11-01"), Some("2026-11-03")),
        ] {
            for lastupdate in [None, lastupdate] {
                assert_eq!(
                    range.ymd_params(lastupdate, today),
                    ymd_params(&range, lastupdate, today)
                );
            }
        }
    }

    #[test]
    fn ymd_with_a_day_and_lastupdate_sends_both() {
        let lastupdate = Some(Timestamp::from_second(1_794_870_000).unwrap());
        assert_eq!(
            ymd_params(
                &range(Some("2026-11-01"), None),
                lastupdate,
                day("2026-11-17")
            ),
            pairs(&[
                ("startdateymd", "2026-11-01"),
                ("enddateymd", "2026-11-17"),
                ("lastupdate", "1794870000")
            ])
        );
    }

    #[test]
    fn day_windows_split_the_range_into_local_days() {
        let range = range(Some("2026-11-17"), Some("2026-11-18"));
        // 2026-11-17 00:00 +09:00 is 1794841200; each window ends one second before the next.
        let windows = range.day_windows(day("2026-11-30"), &tokyo(), SignedDuration::ZERO);
        assert_eq!(
            unix(&windows),
            [(1794841200, 1794927599), (1794927600, 1795013999)]
        );
        assert_eq!(windows[0].day, date(2026, 11, 17));
        assert_eq!(windows[1].day, date(2026, 11, 18));
    }

    #[test]
    fn day_windows_can_start_before_midnight() {
        // For sleep a day is the night that ends on it: noon before to noon.
        let range = range(Some("2026-11-17"), Some("2026-11-17"));
        assert_eq!(
            unix(&range.day_windows(day("2026-11-30"), &tokyo(), SLEEP_DAY_START)),
            [(1794798000, 1794884399)]
        );
    }

    #[test]
    fn day_windows_default_to_the_last_seven_days() {
        let windows = DayRange::default().day_windows(
            day("2026-11-17"),
            &TimeZone::UTC,
            SignedDuration::ZERO,
        );
        assert_eq!(windows.len(), DEFAULT_SPAN_DAYS as usize);
        assert_eq!(
            windows.last().unwrap().end.as_second() + 1,
            TimeZone::UTC
                .to_timestamp(day("2026-11-18").to_datetime(Time::midnight()))
                .unwrap()
                .as_second()
        );
        assert_eq!(windows[0].day, date(2026, 11, 11));
    }

    #[test]
    fn a_start_after_the_end_has_no_windows() {
        let range = range(Some("2026-11-18"), Some("2026-11-17"));
        assert!(
            range
                .day_windows(day("2026-11-30"), &tokyo(), SignedDuration::ZERO)
                .is_empty()
        );
    }

    #[test]
    fn days_in_a_daylight_saving_gap_are_left_out_and_folds_take_the_earlier_instant() {
        let new_york = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // Midnight exists on every New York day, but 02:30 on 2026-03-08 does
        // not (gap) and 01:30 on 2026-11-01 happens twice (fold).
        let gap = DayRange::new(Some(date(2026, 3, 8)), Some(date(2026, 3, 8)));
        let start = SignedDuration::from_mins(150);
        assert!(
            gap.day_windows(date(2026, 12, 1), &new_york, start)
                .is_empty()
        );
        let fold = DayRange::new(Some(date(2026, 11, 1)), Some(date(2026, 11, 1)));
        let windows = fold.day_windows(date(2026, 12, 1), &new_york, SignedDuration::from_mins(90));
        // 01:30 EDT (-04:00) is 05:30 UTC.
        assert_eq!(windows[0].start.to_string(), "2026-11-01T05:30:00Z");
    }
}
