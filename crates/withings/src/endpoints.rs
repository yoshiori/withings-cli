//! Typed requests, one per Withings action this crate models.

use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::models::{
    Activity, IntradayEntry, MeasureCategory, MeasureGroup, MeasureType, SleepSegment,
    SleepSummary, Workout, entries_from_body, segments_from_body,
};
use crate::range::{Params, SLEEP_DAY_START, timestamp_params, ymd_params};
use crate::{Client, DayRange, DayWindow, Pages, Result};

const DATA_FIELDS: &str = "data_fields";

impl Client {
    /// Body measurements: `measure getmeas`, paged, listed under
    /// `measuregrps`.
    ///
    /// ```no_run
    /// # async fn run(client: withings::Client) -> withings::Result<()> {
    /// use withings::DayRange;
    /// use withings::jiff::{civil::date, tz::TimeZone};
    /// use withings::models::{MeasureCategory, MeasureType, to_records};
    ///
    /// let tz = TimeZone::UTC;
    /// let groups = client
    ///     .measures()
    ///     .days(DayRange::new(Some(date(2026, 11, 1)), Some(date(2026, 11, 30))))
    ///     .types([MeasureType::Weight, MeasureType::FatRatio])
    ///     .category(MeasureCategory::Real)
    ///     .list(&tz)
    ///     .all()
    ///     .await?;
    /// for record in to_records(&groups, &tz) {
    ///     println!("{}", serde_json::to_string(&record).unwrap());
    /// }
    /// # Ok(()) }
    /// ```
    pub fn measures(&self) -> MeasureRequest {
        MeasureRequest {
            client: self.clone(),
            range: DayRange::default(),
            lastupdate: None,
            types: None,
            category: None,
        }
    }

    /// Daily activity of Withings devices: `v2/measure getactivity`, paged,
    /// listed under `activities`.
    pub fn activity(&self) -> DailyRequest<Activity> {
        DailyRequest::new(self, "v2/measure", "getactivity", "activities")
    }

    /// Nightly sleep summaries of Withings devices: `v2/sleep getsummary`,
    /// paged, listed under `series`.
    pub fn sleep_summaries(&self) -> DailyRequest<SleepSummary> {
        DailyRequest::new(self, "v2/sleep", "getsummary", "series")
    }

    /// Workouts: `v2/measure getworkouts`, paged, listed under `series`.
    pub fn workouts(&self) -> DailyRequest<Workout> {
        DailyRequest::new(self, "v2/measure", "getworkouts", "series")
    }

    /// Sleep segments, including Apple Health data: `v2/sleep get`, one
    /// request per sleep day (noon the day before to noon, see
    /// [`SLEEP_DAY_START`]), because Withings silently truncates long
    /// ranges. A segment that spans two windows comes back twice; pass the
    /// result to [`dedup_segments`](crate::models::dedup_segments).
    ///
    /// ```no_run
    /// # async fn run(client: withings::Client) -> withings::Result<()> {
    /// use withings::DayRange;
    /// use withings::jiff::{civil::date, tz::TimeZone};
    /// use withings::models::dedup_segments;
    ///
    /// let tz = TimeZone::UTC;
    /// let days = DayRange::new(Some(date(2026, 11, 17)), Some(date(2026, 11, 18)));
    /// let segments = client
    ///     .sleep_segments()
    ///     .days(days)
    ///     .data_fields("hr,rr")
    ///     .per_day(date(2026, 12, 6), &tz)
    ///     .all()
    ///     .await?;
    /// for segment in dedup_segments(segments) {
    ///     println!("{:?}", segment.to_local_row(&tz)?);
    /// }
    /// # Ok(()) }
    /// ```
    pub fn sleep_segments(&self) -> DayByDayRequest<SleepSegment> {
        DayByDayRequest::new(self, "v2/sleep", "get", SLEEP_DAY_START, segments_from_body)
    }

    /// Activity minute by minute, including Apple Health data:
    /// `v2/measure getintradayactivity`, one request per calendar day
    /// (Withings returns at most 24 hours per request).
    pub fn intraday_activity(&self) -> DayByDayRequest<IntradayEntry> {
        DayByDayRequest::new(
            self,
            "v2/measure",
            "getintradayactivity",
            SignedDuration::ZERO,
            entries_from_body,
        )
    }
}

/// A `measure getmeas` request, made by [`Client::measures`].
///
/// Every setting is optional; without any, Withings chooses what to return.
/// The form is `startdate`, `enddate`, `lastupdate`, `meastypes`,
/// `category`, in that order, each only if set.
#[must_use = "a request does nothing until list is called"]
#[derive(Clone)]
pub struct MeasureRequest {
    client: Client,
    range: DayRange,
    lastupdate: Option<Timestamp>,
    types: Option<Vec<MeasureType>>,
    category: Option<MeasureCategory>,
}

impl MeasureRequest {
    /// The days to cover, in the time zone passed to [`list`](Self::list):
    /// `startdate` is the start of the first day and `enddate` the last
    /// second of the last day. An open end sends no bound.
    pub fn days(mut self, range: DayRange) -> Self {
        self.range = range;
        self
    }

    /// Only groups created or changed after this instant (`lastupdate`).
    pub fn lastupdate(mut self, since: Timestamp) -> Self {
        self.lastupdate = Some(since);
        self
    }

    /// Only these measure types (`meastypes`); otherwise every type.
    pub fn types(mut self, types: impl IntoIterator<Item = MeasureType>) -> Self {
        self.types = Some(types.into_iter().collect());
        self
    }

    /// Only real measurements or only goals (`category`); otherwise
    /// Withings' default.
    pub fn category(mut self, category: MeasureCategory) -> Self {
        self.category = Some(category);
        self
    }

    /// The form parameters, in the order they are sent.
    fn params(&self, tz: &TimeZone) -> Params {
        let mut params = timestamp_params(&self.range, self.lastupdate, tz);
        if let Some(types) = &self.types {
            let ids: Vec<String> = types.iter().map(|t| t.id().to_string()).collect();
            params.push(("meastypes".into(), ids.join(",")));
        }
        if let Some(category) = self.category {
            params.push(("category".into(), category.id().to_string()));
        }
        params
    }

    /// Lists the measure groups. `tz` turns the days into instants.
    pub fn list(&self, tz: &TimeZone) -> Pages<MeasureGroup> {
        Pages::new(
            self.client.clone(),
            "measure",
            "getmeas",
            self.params(tz),
            "measuregrps",
        )
    }
}

impl fmt::Debug for MeasureRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeasureRequest")
            .field("range", &self.range)
            .field("lastupdate", &self.lastupdate)
            .field("types", &self.types)
            .field("category", &self.category)
            .finish_non_exhaustive()
    }
}

/// A paged request of a v2 service that takes days (`startdateymd` /
/// `enddateymd`), made by [`Client::activity`], [`Client::sleep_summaries`]
/// and [`Client::workouts`].
///
/// Withings fails these requests unless both dates are present, so both are
/// always sent ([`DayRange::days`] fills an open end), except when only
/// [`lastupdate`](Self::lastupdate) is set and no day is: then only
/// `lastupdate` is sent, as the spec describes it as the alternative to the
/// dates. The form is `startdateymd`, `enddateymd`, `lastupdate`,
/// `data_fields`, in that order.
#[must_use = "a request does nothing until list is called"]
pub struct DailyRequest<T> {
    client: Client,
    service: &'static str,
    action: &'static str,
    list_key: &'static str,
    range: DayRange,
    lastupdate: Option<Timestamp>,
    data_fields: Option<String>,
    item: PhantomData<fn() -> T>,
}

impl<T> Clone for DailyRequest<T> {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            service: self.service,
            action: self.action,
            list_key: self.list_key,
            range: self.range,
            lastupdate: self.lastupdate,
            data_fields: self.data_fields.clone(),
            item: PhantomData,
        }
    }
}

impl<T: DeserializeOwned> DailyRequest<T> {
    fn new(
        client: &Client,
        service: &'static str,
        action: &'static str,
        list_key: &'static str,
    ) -> Self {
        Self {
            client: client.clone(),
            service,
            action,
            list_key,
            range: DayRange::default(),
            lastupdate: None,
            data_fields: None,
            item: PhantomData,
        }
    }

    /// The days to cover; see [`DayRange::days`] for open ends.
    pub fn days(mut self, range: DayRange) -> Self {
        self.range = range;
        self
    }

    /// Only items created or changed after this instant (`lastupdate`).
    pub fn lastupdate(mut self, since: Timestamp) -> Self {
        self.lastupdate = Some(since);
        self
    }

    /// The `data_fields` to ask for, comma-separated as Withings expects
    /// (such as `steps,distance`). Sent as given.
    pub fn data_fields(mut self, fields: impl Into<String>) -> Self {
        self.data_fields = Some(fields.into());
        self
    }

    fn params(&self, today: Date) -> Params {
        let mut params = ymd_params(&self.range, self.lastupdate, today);
        if let Some(fields) = &self.data_fields {
            params.push((DATA_FIELDS.into(), fields.clone()));
        }
        params
    }

    /// Lists the items. `today` fills an open end of the days.
    pub fn list(&self, today: Date) -> Pages<T> {
        Pages::new(
            self.client.clone(),
            self.service,
            self.action,
            self.params(today),
            self.list_key,
        )
    }
}

impl<T> fmt::Debug for DailyRequest<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DailyRequest")
            .field("service", &self.service)
            .field("action", &self.action)
            .field("range", &self.range)
            .field("lastupdate", &self.lastupdate)
            .field("data_fields", &self.data_fields)
            .finish_non_exhaustive()
    }
}

type DecodeBody<T> = fn(Value) -> Result<Vec<T>>;

/// A request sent once per day, made by [`Client::sleep_segments`] and
/// [`Client::intraday_activity`].
///
/// Each day is a [`DayWindow`] of [`DayRange::day_windows`] (an open end is
/// filled as [`DayRange::days`] describes); its request is `startdate`,
/// `enddate` (Unix seconds, inclusive) and then `data_fields` if set.
#[must_use = "a request does nothing until per_day is called"]
pub struct DayByDayRequest<T> {
    client: Client,
    service: &'static str,
    action: &'static str,
    day_start: SignedDuration,
    decode: DecodeBody<T>,
    range: DayRange,
    data_fields: Option<String>,
}

impl<T> Clone for DayByDayRequest<T> {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            service: self.service,
            action: self.action,
            day_start: self.day_start,
            decode: self.decode,
            range: self.range,
            data_fields: self.data_fields.clone(),
        }
    }
}

impl<T> DayByDayRequest<T> {
    fn new(
        client: &Client,
        service: &'static str,
        action: &'static str,
        day_start: SignedDuration,
        decode: DecodeBody<T>,
    ) -> Self {
        Self {
            client: client.clone(),
            service,
            action,
            day_start,
            decode,
            range: DayRange::default(),
            data_fields: None,
        }
    }

    /// The days to cover; see [`DayRange::days`] for open ends.
    pub fn days(mut self, range: DayRange) -> Self {
        self.range = range;
        self
    }

    /// The `data_fields` to ask for, comma-separated as Withings expects
    /// (such as `hr,rr`). Sent as given.
    pub fn data_fields(mut self, fields: impl Into<String>) -> Self {
        self.data_fields = Some(fields.into());
        self
    }

    /// The days to fetch, one request each. `today` fills an open end of the
    /// days and `tz` turns them into instants.
    pub fn per_day(&self, today: Date, tz: &TimeZone) -> PerDay<T> {
        let mut params = Params::new();
        if let Some(fields) = &self.data_fields {
            params.push((DATA_FIELDS.into(), fields.clone()));
        }
        PerDay {
            client: self.client.clone(),
            service: self.service,
            action: self.action,
            params,
            windows: self.range.day_windows(today, tz, self.day_start).into(),
            decode: self.decode,
        }
    }
}

impl<T> fmt::Debug for DayByDayRequest<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DayByDayRequest")
            .field("service", &self.service)
            .field("action", &self.action)
            .field("range", &self.range)
            .field("data_fields", &self.data_fields)
            .finish_non_exhaustive()
    }
}

/// The days of a [`DayByDayRequest`], fetched lazily, one request per day,
/// oldest first.
///
/// Nothing is requested until a method is called. After an error, calling
/// [`next_day`](Self::next_day) again retries the same day.
///
/// # Cancellation safety
///
/// [`next_day`](Self::next_day) is cancellation safe: a day is consumed only
/// after its response has arrived and been decoded. [`all`](Self::all)
/// consumes the collector, so dropping its future discards what it had
/// collected.
#[must_use = "PerDay is lazy and does nothing until next_day or all is awaited"]
pub struct PerDay<T> {
    client: Client,
    service: &'static str,
    action: &'static str,
    params: Params,
    windows: VecDeque<DayWindow>,
    decode: DecodeBody<T>,
}

/// One day of a [`PerDay`]: the window that was requested and its items.
#[derive(Debug, Clone)]
pub struct Day<T> {
    window: DayWindow,
    items: Vec<T>,
}

impl<T> Day<T> {
    /// The day and the instants requested for it.
    pub fn window(&self) -> DayWindow {
        self.window
    }

    /// The items of the day.
    pub fn items(&self) -> &[T] {
        &self.items
    }

    /// Consumes the day, returning its items.
    pub fn into_items(self) -> Vec<T> {
        self.items
    }
}

impl<T> PerDay<T> {
    /// The days not fetched yet.
    pub fn remaining(&self) -> impl Iterator<Item = DayWindow> + '_ {
        self.windows.iter().copied()
    }

    /// Fetches the next day, or returns `None` when every day is done.
    ///
    /// # Errors
    ///
    /// Any [error of a request](crate::Error#errors-of-a-request), and
    /// [`Error::InvalidResponse`](crate::Error::InvalidResponse) for a body
    /// of an unexpected shape. The next call retries the same day.
    pub async fn next_day(&mut self) -> Result<Option<Day<T>>> {
        let Some(window) = self.windows.front().copied() else {
            return Ok(None);
        };
        let mut params: Params = vec![
            ("startdate".into(), window.start.as_second().to_string()),
            ("enddate".into(), window.end.as_second().to_string()),
        ];
        params.extend(self.params.iter().cloned());
        let body: Value = self
            .client
            .call_json(self.service, self.action, &params)
            .await?;
        let items = (self.decode)(body)?;
        self.windows.pop_front();
        Ok(Some(Day { window, items }))
    }

    /// Fetches every remaining day and returns all items, day by day in
    /// order.
    ///
    /// # Errors
    ///
    /// The first error [`next_day`](Self::next_day) returns; the items
    /// collected before it are discarded.
    pub async fn all(mut self) -> Result<Vec<T>> {
        let mut items = Vec::new();
        while let Some(day) = self.next_day().await? {
            items.extend(day.items);
        }
        Ok(items)
    }
}

impl<T> fmt::Debug for PerDay<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PerDay")
            .field("service", &self.service)
            .field("action", &self.action)
            .field("remaining_days", &self.windows.len())
            .finish_non_exhaustive()
    }
}
