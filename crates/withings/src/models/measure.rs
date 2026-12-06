//! Body measurements (`measure getmeas`): measure groups, measure types, and
//! the flat records computed from them.

use std::collections::BTreeMap;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;

use super::{ParseNameError, int_enum, wire_model};
use crate::OffsetDateTime;

int_enum! {
    /// A `meastype`: what a [`Measure`] measures.
    ///
    /// The codes and descriptions come from the `meastype` table of
    /// `measure getmeas` in the Withings OpenAPI document; the names are this
    /// crate's (the spec has descriptions only) and are the names the
    /// `withings` CLI has always printed.
    ///
    /// Looser than the spec: codes 182 (blood glucose), 302 (SpO2) and 303
    /// (heart pulse), all "only for Smart Meter" devices, are documented but
    /// parse to `Unknown` (named `type_182`, ...). Naming them would rename
    /// the CLI's output columns for those devices, so it waits for a
    /// deliberate release.
    pub enum MeasureType {
        unknown_prefix: "type",
        kind: "measure type",
        id_name: "meastype",
        /// Weight (kg).
        Weight = 1 => "weight",
        /// Height (meter).
        Height = 4 => "height",
        /// Fat free mass (kg).
        FatFreeMass = 5 => "fat_free_mass",
        /// Fat ratio (%).
        FatRatio = 6 => "fat_ratio",
        /// Fat mass weight (kg).
        FatMass = 8 => "fat_mass",
        /// Diastolic blood pressure (mmHg).
        DiastolicBp = 9 => "diastolic_bp",
        /// Systolic blood pressure (mmHg).
        SystolicBp = 10 => "systolic_bp",
        /// Heart pulse (bpm), only for BPM and scale devices.
        HeartPulse = 11 => "heart_pulse",
        /// Temperature (celsius).
        Temperature = 12 => "temperature",
        /// SpO2 (%).
        Spo2 = 54 => "spo2",
        /// Body temperature (celsius).
        BodyTemperature = 71 => "body_temperature",
        /// Skin temperature (celsius).
        SkinTemperature = 73 => "skin_temperature",
        /// Muscle mass (kg).
        MuscleMass = 76 => "muscle_mass",
        /// Hydration (kg).
        Hydration = 77 => "hydration",
        /// Bone mass (kg).
        BoneMass = 88 => "bone_mass",
        /// Pulse wave velocity (m/s).
        PulseWaveVelocity = 91 => "pulse_wave_velocity",
        /// VO2 max (ml/min/kg).
        Vo2Max = 123 => "vo2max",
        /// Atrial fibrillation result (a classification, not a quantity).
        AfibEcg = 130 => "afib_ecg",
        /// QRS interval duration based on the ECG signal.
        QrsInterval = 135 => "qrs_interval",
        /// PR interval duration based on the ECG signal.
        PrInterval = 136 => "pr_interval",
        /// QT interval duration based on the ECG signal.
        QtInterval = 137 => "qt_interval",
        /// Corrected QT interval duration based on the ECG signal.
        QtcInterval = 138 => "qtc_interval",
        /// Atrial fibrillation result from PPG.
        AfibPpg = 139 => "afib_ppg",
        /// Urinary pH.
        UrinePh = 147 => "urine_ph",
        /// Urine specific gravity.
        UrineSpecificGravity = 148 => "urine_specific_gravity",
        /// Urinary nitrites (µmol/L).
        UrineNitrites = 151 => "urine_nitrites",
        /// Vascular age.
        VascularAge = 155 => "vascular_age",
        /// Nerve health score, conductance with 2 electrodes, feet.
        NerveHealthScoreFeet = 167 => "nerve_health_score_feet",
        /// Extracellular water (kg).
        ExtracellularWater = 168 => "extracellular_water",
        /// Intracellular water (kg).
        IntracellularWater = 169 => "intracellular_water",
        /// Visceral fat (without unit).
        VisceralFat = 170 => "visceral_fat",
        /// Fat free mass for segments.
        FatFreeMassSegments = 173 => "fat_free_mass_segments",
        /// Fat mass for segments.
        FatMassSegments = 174 => "fat_mass_segments",
        /// Muscle mass for segments.
        MuscleMassSegments = 175 => "muscle_mass_segments",
        /// Nerve response score (NRS).
        NerveResponseScore = 196 => "nerve_response_score",
        /// Urinary ketones (mmol/L).
        UrineKetones = 204 => "urine_ketones",
        /// Urinary vitamin C (mmol/L).
        UrineVitaminC = 205 => "urine_vitamin_c",
        /// Basal metabolic rate (BMR).
        Bmr = 226 => "bmr",
        /// Metabolic age.
        MetabolicAge = 227 => "metabolic_age",
        /// Electrochemical skin conductance (ESC).
        ElectrochemicalSkinConductance = 229 => "electrochemical_skin_conductance",
        /// Urinary calcium (mmol/L).
        UrineCalcium = 248 => "urine_calcium",
        /// Urinary creatinine (mmol/L).
        UrineCreatinine = 249 => "urine_creatinine",
        /// Urinary calcium/creatinine ratio (mmol/mmol).
        UrineCalciumCreatinineRatio = 251 => "urine_calcium_creatinine_ratio",
    }
}

int_enum! {
    /// The `category` of a measure group, and of the `category` request
    /// parameter.
    pub enum MeasureCategory {
        unknown_prefix: "category",
        kind: "measure category",
        id_name: "category",
        /// `1`: a real measurement.
        Real = 1 => "real",
        /// `2`: a user objective (a goal typed in the app).
        Goal = 2 => "goal",
    }
}

/// Comma-separated measure type names or ids, such as `weight, fat_ratio,76`.
/// Spaces around each item and empty items are ignored; a number is taken
/// as an id whether or not it is known.
///
/// # Errors
///
/// [`ParseNameError`] for an item that is neither a known name nor an
/// integer; its message lists the known names.
pub fn parse_types(list: &str) -> Result<Vec<MeasureType>, ParseNameError> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::parse)
        .collect()
}

wire_model! {
    /// A measure group of `measure getmeas`: measures taken together, such as
    /// the systolic and diastolic pressure and the pulse of one blood
    /// pressure reading.
    ///
    /// `grpid`, `date`, `category` and `measures` are required here although
    /// the spec marks nothing as required: a group without them cannot be
    /// placed or shown.
    pub struct MeasureGroup {
        /// Unique identifier of the measure group.
        pub grpid: i64,
        /// The way the measure was attributed to the user.
        pub attrib: Option<i64>,
        /// Unix time when the measures were taken.
        pub date: i64,
        /// Unix time when the measures were stored.
        pub created: Option<i64>,
        /// Unix time when the measures were last updated.
        pub modified: Option<i64>,
        /// Real measurement or user objective.
        pub category: MeasureCategory,
        /// ID of the device that tracked the data.
        pub deviceid: Option<String>,
        /// ID of the device that tracked the data.
        pub hash_deviceid: Option<String>,
        /// The measures of the group.
        pub measures: Vec<Measure>,
        /// Device model.
        pub model: Option<String>,
        /// Device model ID.
        pub model_id: Option<i64>,
        /// Deprecated: always empty, per the spec.
        pub comment: Option<String>,
    }
}

wire_model! {
    /// One measure of a [`MeasureGroup`]: `value × 10^unit` of a
    /// [`MeasureType`].
    ///
    /// `value`, `type` and `unit` are required here although the spec marks
    /// nothing as required: without them there is no measurement.
    pub struct Measure {
        /// The value without its decimal exponent; see [`scaled`].
        pub value: i64,
        /// What is measured.
        pub r#type: MeasureType,
        /// The power of ten to multiply `value` by.
        pub unit: i32,
        /// Deprecated.
        pub algo: Option<i64>,
        /// Deprecated.
        pub fm: Option<i64>,
        /// The device's position during the measure.
        pub position: Option<i64>,
    }
}

impl Measure {
    /// The real value, `value × 10^unit` (see [`scaled`]).
    pub fn scaled(&self) -> f64 {
        scaled(self.value, self.unit)
    }
}

/// `value × 10^unit`, the real value of a [`Measure`]: 6845 with unit -2
/// is 68.45.
///
/// With a negative `unit` the result is rounded to that many decimals, so
/// that 5555e-2 is the `f64` nearest 55.55, not 55.550000000000004.
pub fn scaled(value: i64, unit: i32) -> f64 {
    // Integers beyond 2^53 lose precision as f64; measures never get there.
    #[allow(clippy::cast_precision_loss)]
    let raw = value as f64 * 10f64.powi(unit);
    if unit < 0 {
        let factor = 10f64.powi(-unit);
        (raw * factor).round() / factor
    } else {
        raw
    }
}

/// Whether a [`MeasureRecord`] is a measurement or a goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum RecordCategory {
    /// A real measurement (`category` 1).
    Real,
    /// Anything else, in practice a goal typed in the app (`category` 2).
    Goal,
}

/// A measure group as one flat record, as the `withings measure` command
/// prints it.
///
/// It serializes as `{"date": ..., "grpid": ..., "category": ..., <name>:
/// <value>, ...}`: the fixed fields, then one key per measure named by
/// [`MeasureType::name`] (an unknown type is `type_<id>`) in alphabetical
/// order, each value [`scaled`]. Two measures of the same type keep the
/// last.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct MeasureRecord {
    /// When the measures were taken, in the time zone passed to
    /// [`to_records`].
    pub date: OffsetDateTime,
    /// The group's ID.
    pub grpid: i64,
    /// Measurement or goal.
    pub category: RecordCategory,
    /// The measures by type name.
    #[serde(flatten)]
    pub values: BTreeMap<String, f64>,
}

/// The groups as records in `tz`, oldest first (ties by `grpid`). A group
/// whose `date` is outside the instants `jiff` can represent is left out.
pub fn to_records(groups: &[MeasureGroup], tz: &TimeZone) -> Vec<MeasureRecord> {
    let mut records: Vec<MeasureRecord> = groups
        .iter()
        .filter_map(|group| {
            let date = OffsetDateTime::in_zone(Timestamp::from_second(group.date).ok()?, tz);
            let values = group
                .measures
                .iter()
                .map(|m| (m.r#type.name().into_owned(), m.scaled()))
                .collect();
            let category = if group.category == MeasureCategory::Real {
                RecordCategory::Real
            } else {
                RecordCategory::Goal
            };
            Some(MeasureRecord {
                date,
                grpid: group.grpid,
                category,
                values,
            })
        })
        .collect();
    records.sort_by_key(|r| (r.date.timestamp(), r.grpid));
    records
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::Offset;
    use serde_json::json;

    fn tokyo() -> TimeZone {
        TimeZone::fixed(Offset::constant(9))
    }

    fn group(grpid: i64, date: i64, category: i64, measures: &[(i64, i64, i32)]) -> MeasureGroup {
        let measures: Vec<_> = measures
            .iter()
            .map(|&(kind, value, unit)| json!({"value": value, "type": kind, "unit": unit}))
            .collect();
        serde_json::from_value(json!({
            "grpid": grpid, "date": date, "category": category, "measures": measures
        }))
        .unwrap()
    }

    #[test]
    fn scales_by_the_unit_exponent() {
        assert_eq!(scaled(6845, -2), 68.45);
        assert_eq!(scaled(185, -1), 18.5);
        assert_eq!(scaled(7, 1), 70.0);
    }

    #[test]
    fn scaling_rounds_to_the_precision_sent() {
        // Without the rounding these are not the nearest f64 to the decimal.
        assert_ne!(5555f64 * 10f64.powi(-2), 55.55);
        assert_eq!(scaled(5555, -2).to_string(), "55.55");
        assert_eq!(scaled(7012, -3).to_string(), "7.012");
        assert_eq!(scaled(10003, -1).to_string(), "1000.3");

        assert_eq!(scaled(6845, -2).to_string(), "68.45");
        assert_eq!(scaled(10003, -3).to_string(), "10.003");
        assert_eq!(scaled(-6845, -2), -68.45);
        assert_eq!(scaled(5, 0), 5.0);
    }

    #[test]
    fn scaling_rounds_to_nearest_not_down() {
        // 29 * 0.01 * 100 is just below 29 in f64, so truncating instead of
        // rounding would print 0.28.
        assert!(29f64 * 10f64.powi(-2) * 100.0 < 29.0);
        assert_eq!(scaled(29, -2), 0.29);
        assert_eq!(scaled(116, -2), 1.16);
    }

    #[test]
    fn names_known_and_unknown_types() {
        assert_eq!(MeasureType::from_id(1).name(), "weight");
        assert_eq!(MeasureType::from_id(76).name(), "muscle_mass");
        assert_eq!(MeasureType::from_id(170).name(), "visceral_fat");
        assert_eq!(MeasureType::from_id(226).name(), "bmr");
        assert_eq!(MeasureType::from_id(999).name(), "type_999");
    }

    #[test]
    fn parses_names_and_ids() {
        let ids: Vec<i64> = parse_types("weight, fat_ratio,76")
            .unwrap()
            .iter()
            .map(MeasureType::id)
            .collect();
        assert_eq!(ids, [1, 6, 76]);
        let ids: Vec<i64> = parse_types("999,,1")
            .unwrap()
            .iter()
            .map(MeasureType::id)
            .collect();
        assert_eq!(ids, [999, 1]);
    }

    #[test]
    fn rejects_an_unknown_name_and_lists_the_known_ones() {
        let err = parse_types("weight,wieght").unwrap_err();
        assert_eq!(err.name(), "wieght");
        let err = err.to_string();
        assert!(err.contains("wieght") && err.contains("fat_ratio"), "{err}");
        assert!(err.contains("meastype"), "{err}");
    }

    #[test]
    fn flattens_groups_into_named_values_oldest_first() {
        let groups = [
            group(
                2,
                1_794_870_000,
                1,
                &[(1, 6845, -2), (6, 185, -1), (999, 3, 0)],
            ),
            group(1, 1_794_783_600, 2, &[(1, 6300, -2)]),
        ];
        let records = to_records(&groups, &tokyo());
        assert_eq!(records.iter().map(|r| r.grpid).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(records[0].category, RecordCategory::Goal);
        let r = &records[1];
        assert_eq!(
            (r.category, r.date.to_string()),
            (
                RecordCategory::Real,
                "2026-11-17T08:00:00+09:00".to_string()
            )
        );
        assert_eq!(
            serde_json::to_string(r).unwrap(),
            r#"{"date":"2026-11-17T08:00:00+09:00","grpid":2,"category":"real","fat_ratio":18.5,"type_999":3.0,"weight":68.45}"#
        );
    }

    #[test]
    fn records_tie_on_the_date_by_grpid_and_any_other_category_is_a_goal() {
        let groups = [
            group(9, 100, 1, &[]),
            group(3, 100, 5, &[]),
            group(4, 50, 1, &[]),
        ];
        let records = to_records(&groups, &TimeZone::UTC);
        assert_eq!(
            records.iter().map(|r| r.grpid).collect::<Vec<_>>(),
            [4, 3, 9]
        );
        assert_eq!(records[1].category, RecordCategory::Goal);
        assert_eq!(
            serde_json::to_string(&records[0]).unwrap(),
            r#"{"date":"1970-01-01T00:00:50+00:00","grpid":4,"category":"real"}"#
        );
    }

    #[test]
    fn a_group_out_of_range_is_left_out() {
        let groups = [group(1, i64::MAX, 1, &[]), group(2, 0, 1, &[])];
        let records = to_records(&groups, &TimeZone::UTC);
        assert_eq!(records.iter().map(|r| r.grpid).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn the_last_measure_of_a_type_wins() {
        let records = to_records(&[group(1, 0, 1, &[(1, 1, 0), (1, 2, 0)])], &TimeZone::UTC);
        assert_eq!(records[0].values["weight"], 2.0);
    }
}
