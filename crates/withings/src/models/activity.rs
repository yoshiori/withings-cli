//! Daily activity (`v2/measure getactivity`).

use jiff::civil::Date;

use super::wire_model;

wire_model! {
    /// One day of `v2/measure getactivity`: activity aggregated per day.
    ///
    /// The aggregates (`steps`, `distance`, `elevation`, `soft`, `moderate`,
    /// `intense`, `active`, `calories`, `totalcalories`, `hr_average`,
    /// `hr_min`, `hr_max`, `hr_zone_0` to `hr_zone_3`, ...) depend on the
    /// device and on `data_fields`, so they are kept in
    /// [`extra`](Self::extra), where numbers keep the form they were sent in.
    ///
    /// Data synced from Apple Health does not appear here; use
    /// [`Client::intraday_activity`](crate::Client::intraday_activity).
    pub struct Activity {
        /// The day of the aggregated data.
        pub date: Option<Date>,
        /// Time zone of the day, such as `Europe/Paris`.
        pub timezone: Option<String>,
        /// ID of the device that tracked the data.
        pub deviceid: Option<String>,
        /// ID of the device that tracked the data.
        pub hash_deviceid: Option<String>,
        /// Where the data comes from: 1 for Withings, 18 for an external source.
        pub brand: Option<i64>,
        /// Whether a Withings tracker tracked the data (rather than a phone
        /// app or another source).
        pub is_tracker: Option<bool>,
        /// Unix time of the last modification.
        pub modified: Option<i64>,
        /// Device model.
        pub model: Option<String>,
        /// Device model ID. (`modelid` here, `model_id` elsewhere.)
        pub modelid: Option<i64>,
    }
}
