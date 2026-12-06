//! Workouts (`v2/measure getworkouts`).

use jiff::civil::Date;
use serde_json::{Map, Value};

use super::wire_model;

wire_model! {
    /// One workout of `v2/measure getworkouts`.
    ///
    /// The metrics in `data` (`calories`, `distance`, `steps`, `hr_average`,
    /// `intensity`, `pool_laps`, ...) depend on the category and the device,
    /// so `data` is kept as a JSON object. `category` is the spec's workout
    /// category code (1 walk, 2 run, ...), kept as a number: the table has
    /// over a hundred entries and nothing here depends on it.
    pub struct Workout {
        /// ID of the workout.
        pub id: Option<i64>,
        /// Workout category code.
        pub category: Option<i64>,
        /// Time zone of the workout, such as `Europe/Paris`.
        pub timezone: Option<String>,
        /// The source of the workout (a device model ID).
        pub model: Option<i64>,
        /// The way the workout was attributed to the user.
        pub attrib: Option<i64>,
        /// Unix time the workout starts.
        pub startdate: Option<i64>,
        /// Unix time the workout ends.
        pub enddate: Option<i64>,
        /// The day of the workout.
        pub date: Option<Date>,
        /// Unix time of the last modification.
        pub modified: Option<i64>,
        /// ID of the device that tracked the data.
        pub deviceid: Option<String>,
        /// The workout metrics.
        pub data: Option<Map<String, Value>>,
    }
}
