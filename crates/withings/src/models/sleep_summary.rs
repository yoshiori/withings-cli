//! Nightly sleep summaries (`v2/sleep getsummary`).

use jiff::civil::Date;
use serde_json::{Map, Value};

use super::wire_model;

wire_model! {
    /// One night of `v2/sleep getsummary`.
    ///
    /// The metrics in `data` (`total_sleep_time`, `sleep_score`,
    /// `hr_average`, `night_events`, ...) depend on the device and on
    /// `data_fields`, so `data` is kept as a JSON object.
    ///
    /// Data synced from Apple Health does not appear here; use
    /// [`Client::sleep_segments`](crate::Client::sleep_segments).
    pub struct SleepSummary {
        /// ID of the summary.
        pub id: Option<i64>,
        /// Time zone of the night, such as `Europe/Paris`.
        pub timezone: Option<String>,
        /// The source: 16 for a tracker, 32 for a sleep monitor.
        pub model: Option<i64>,
        /// Device model ID.
        pub model_id: Option<i64>,
        /// Unix time the sleep starts.
        pub startdate: Option<i64>,
        /// Unix time the sleep ends.
        pub enddate: Option<i64>,
        /// The day of the night.
        pub date: Option<Date>,
        /// Unix time the summary was created.
        pub created: Option<i64>,
        /// Unix time of the last modification.
        pub modified: Option<i64>,
        /// ID of the device that tracked the data.
        pub hash_deviceid: Option<String>,
        /// Whether the night is complete.
        pub completed: Option<bool>,
        /// The sleep metrics.
        pub data: Option<Map<String, Value>>,
    }
}
