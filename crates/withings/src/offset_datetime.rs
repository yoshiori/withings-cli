use std::fmt;

use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};

/// An instant together with the UTC offset to present it in.
///
/// Withings sends instants as Unix seconds; this type is what this crate
/// turns them into for people, in a given time zone (see
/// [`MeasureRecord::date`](crate::models::MeasureRecord::date)).
///
/// # Format
///
/// `Display` and `Serialize` write RFC 3339 with a numeric offset (`+00:00`,
/// never `Z`) and fractional seconds only when they are non-zero, such as
/// `2026-11-17T08:00:00+09:00`.
///
/// # Equality and ordering
///
/// Equality and hashing consider both the instant and the offset. Ordering
/// sorts by instant first and breaks ties by offset. To compare instants
/// only, compare [`timestamp()`](Self::timestamp).
///
/// ```
/// use withings::OffsetDateTime;
/// use withings::jiff::{Timestamp, tz::TimeZone};
///
/// let tokyo = TimeZone::fixed(withings::jiff::tz::offset(9));
/// let t = OffsetDateTime::in_zone(Timestamp::from_second(1_794_870_000)?, &tokyo);
/// assert_eq!(t.to_string(), "2026-11-17T08:00:00+09:00");
/// # Ok::<(), withings::jiff::Error>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OffsetDateTime {
    // Field order matters: the derived `Ord` compares the instant first.
    timestamp: Timestamp,
    offset: Offset,
}

impl OffsetDateTime {
    /// Creates a value from an instant and the offset to present it in.
    pub fn new(timestamp: Timestamp, offset: Offset) -> Self {
        Self { timestamp, offset }
    }

    /// The instant with the offset `tz` has at that instant.
    pub fn in_zone(timestamp: Timestamp, tz: &TimeZone) -> Self {
        Self::new(timestamp, tz.to_offset(timestamp))
    }

    /// The instant.
    pub fn timestamp(&self) -> Timestamp {
        self.timestamp
    }

    /// The UTC offset.
    pub fn offset(&self) -> Offset {
        self.offset
    }
}

impl fmt::Debug for OffsetDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OffsetDateTime({self})")
    }
}

impl fmt::Display for OffsetDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const PRINTER: jiff::fmt::temporal::DateTimePrinter =
            jiff::fmt::temporal::DateTimePrinter::new();
        f.write_str(&PRINTER.timestamp_with_offset_to_string(&self.timestamp, self.offset))
    }
}

impl serde::Serialize for OffsetDateTime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(unix: i64, offset_seconds: i32) -> OffsetDateTime {
        OffsetDateTime::new(
            Timestamp::from_second(unix).unwrap(),
            Offset::from_seconds(offset_seconds).unwrap(),
        )
    }

    // The CLI printed chrono's `DateTime<FixedOffset>` serialization; these
    // are the strings it produced for the same instants.
    #[test]
    fn formats_like_the_cli_did() {
        assert_eq!(
            at(1_794_870_000, 9 * 3600).to_string(),
            "2026-11-17T08:00:00+09:00"
        );
        assert_eq!(at(0, 0).to_string(), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            at(0, -(5 * 3600 + 30 * 60)).to_string(),
            "1969-12-31T18:30:00-05:30"
        );
        assert_eq!(
            serde_json::to_string(&at(1_794_929_776, 9 * 3600)).unwrap(),
            r#""2026-11-18T00:36:16+09:00""#
        );
    }

    #[test]
    fn orders_by_instant_first() {
        assert!(at(1, 9 * 3600) > at(0, 10 * 3600));
        assert_ne!(at(0, 0), at(0, 3600));
        assert_eq!(at(0, 0).timestamp(), at(0, 3600).timestamp());
    }

    #[test]
    fn in_zone_uses_the_offset_at_that_instant() {
        let tz = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2026-07-01 is in daylight saving time (-04:00), 2026-01-01 is not.
        let summer = OffsetDateTime::in_zone(Timestamp::from_second(1_782_864_000).unwrap(), &tz);
        let winter = OffsetDateTime::in_zone(Timestamp::from_second(1_767_225_600).unwrap(), &tz);
        assert_eq!(summer.offset().seconds(), -4 * 3600);
        assert_eq!(winter.offset().seconds(), -5 * 3600);
    }
}
