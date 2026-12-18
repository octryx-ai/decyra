//! Points in time of time indexes: milliseconds since the Unix epoch (UTC).
//! A number counts in the `unit` given (milliseconds by default), text is
//! ISO 8601: a date-time with `Z` or an offset, without an offset in UTC,
//! or a date alone (midnight UTC).

use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::Value;

/// The unit of a time given as a number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    /// Milliseconds since the Unix epoch (default).
    #[default]
    Millis,
    /// Seconds since the Unix epoch.
    Seconds,
}

/// Beyond this a float no longer holds every millisecond.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// `value` in milliseconds since the epoch; `None` when it is no time.
/// Fractions of a millisecond are cut towards the past.
pub(crate) fn millis(value: &Value, unit: Unit) -> Option<i64> {
    let (scale, factor) = match unit {
        Unit::Millis => (1, 1.0),
        Unit::Seconds => (1_000, 1_000.0),
    };
    match value {
        Value::Number(n) => match n.as_i64() {
            Some(whole) => whole.checked_mul(scale),
            None => whole_millis(n.as_f64()? * factor),
        },
        Value::String(text) => iso_millis(text),
        _ => None,
    }
}

#[allow(clippy::cast_possible_truncation)] // checked finite and within ±2^53 first
fn whole_millis(ms: f64) -> Option<i64> {
    (ms.is_finite() && ms.abs() < EXACT).then(|| ms.floor() as i64)
}

/// ISO 8601 text in milliseconds since the epoch.
pub(crate) fn iso_millis(text: &str) -> Option<i64> {
    let text = text.trim();
    let Some((_, clock)) = text.split_once(['T', 't', ' ']) else {
        let date: Date = text.parse().ok()?;
        return utc(date.to_datetime(jiff::civil::Time::midnight()));
    };
    if clock.contains(['Z', 'z', '+', '-']) {
        let at: Timestamp = text.parse().ok()?;
        return Some(floor_millis(at));
    }
    utc(text.parse::<DateTime>().ok()?)
}

fn utc(civil: DateTime) -> Option<i64> {
    TimeZone::UTC.to_timestamp(civil).ok().map(floor_millis)
}

/// Whole milliseconds, also before 1970 cut towards the past.
fn floor_millis(at: Timestamp) -> i64 {
    let ms = at.as_nanosecond().div_euclid(1_000_000);
    i64::try_from(ms).unwrap_or(if ms < 0 { i64::MIN } else { i64::MAX })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Unit, iso_millis, millis};

    /// 2026-03-01T00:00:00Z.
    const MARCH: i64 = 1_772_323_200_000;

    #[test]
    fn numbers_count_in_their_unit() {
        let cases = [
            (json!(MARCH), Unit::Millis, Some(MARCH)),
            (json!(1_772_323_200), Unit::Seconds, Some(MARCH)),
            (json!(1_772_323_200.5), Unit::Seconds, Some(MARCH + 500)),
            (json!(-0.5), Unit::Millis, Some(-1)),
            (json!("2026-03-01"), Unit::Seconds, Some(MARCH)),
            (json!(null), Unit::Millis, None),
            (json!(1e300), Unit::Millis, None),
        ];
        for (value, unit, expected) in cases {
            assert_eq!(millis(&value, unit), expected, "{value}");
        }
    }

    #[test]
    fn iso_text_becomes_milliseconds() {
        let cases = [
            ("2026-03-01T00:00:00Z", Some(MARCH)),
            ("2026-03-01T00:00:00", Some(MARCH)),
            ("2026-03-01T01:30:00+01:30", Some(MARCH)),
            ("2026-02-28T23:00:00.250-01:00", Some(MARCH + 250)),
            ("2026-03-01T00:00:00.0009Z", Some(MARCH)),
            ("2026-03-01T01:00:00+0100", Some(MARCH)),
            ("2026-03-01T01:00:00+01", Some(MARCH)),
            ("2026-03-01T00:00:00,5Z", Some(MARCH + 500)),
            ("2026-02-28T23:59:60Z", Some(MARCH - 1_000)),
            ("2026-03-01T00:00Z", Some(MARCH)),
            ("1969-12-31T23:59:59.9995Z", Some(-1)),
            ("2026-02-30", None),
            ("yesterday", None),
        ];
        for (text, expected) in cases {
            assert_eq!(iso_millis(text), expected, "{text}");
        }
    }
}
