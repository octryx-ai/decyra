//! Calendar dates and RFC 3339 timestamps (with offset). A timestamp can
//! be passed on as seconds or milliseconds since the Unix epoch (`as`);
//! then ISO 8601 text without an offset counts as UTC.

use decyra_sdk::{FieldType, Registry};
use jiff::Timestamp;
use jiff::civil::DateTime as Civil;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

const SECONDS: &str = "epochSeconds";
const MILLIS: &str = "epochMillis";

pub(crate) fn register(registry: &mut Registry) {
    registry.field_type(Date);
    registry.field_type(DateTime);
}

/// `YYYY-MM-DD` naming a real day.
fn date(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let number = |from, to| text.get(from..to)?.parse::<u32>().ok();
    let (Some(year), Some(month), Some(day)) = (number(0, 4), number(5, 7), number(8, 10)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// `HH:MM:SS` with optional fraction, then `Z` or `±HH:MM`.
fn time(text: &str) -> bool {
    let two = |s: &str, max: u32| s.len() == 2 && s.parse::<u32>().is_ok_and(|v| v <= max);
    let (clock, offset) = match text.find(['Z', 'z', '+', '-']) {
        Some(i) => text.split_at(i),
        None => return false,
    };
    let clock = clock.split_once('.').map_or(clock, |(whole, fraction)| {
        if !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()) {
            whole
        } else {
            ""
        }
    });
    let parts: Vec<&str> = clock.split(':').collect();
    let clock_ok = parts.len() == 3 && two(parts[0], 23) && two(parts[1], 59) && two(parts[2], 60);
    let offset_ok = matches!(offset, "Z" | "z")
        || offset
            .get(1..)
            .and_then(|o| o.split_once(':'))
            .is_some_and(|(h, m)| two(h, 23) && two(m, 59));
    clock_ok && offset_ok
}

struct Date;

impl FieldType for Date {
    fn kind(&self) -> &'static str {
        "date"
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "format": "date"})
    }
    fn specificity(&self) -> u8 {
        70
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let text = value.as_str().map_or("", str::trim);
        date(text)
            .then(|| json!(text))
            .ok_or_else(|| "not a date (YYYY-MM-DD)".into())
    }
}

struct DateTime;

impl FieldType for DateTime {
    fn kind(&self) -> &'static str {
        "datetime"
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "format": "date-time"})
    }
    fn specificity(&self) -> u8 {
        72
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let text = value.as_str().map_or("", str::trim);
        let valid = text
            .split_once(['T', 't'])
            .is_some_and(|(d, t)| date(d) && time(t));
        valid
            .then(|| json!(text))
            .ok_or_else(|| "not an RFC 3339 timestamp".into())
    }
    fn forms(&self) -> &'static [&'static str] {
        &[SECONDS, MILLIS]
    }
    fn convert(&self, value: &Value, form: &str) -> Result<Value, String> {
        let nanos = value
            .as_str()
            .and_then(epoch_nanos)
            .ok_or("not an ISO 8601 date-time")?;
        // Fractions are cut towards the past, also before 1970.
        let whole = match form {
            SECONDS => nanos.div_euclid(1_000_000_000),
            MILLIS => nanos.div_euclid(1_000_000),
            _ => return Err(format!("type 'datetime' has no form '{form}'")),
        };
        i64::try_from(whole)
            .map(Value::from)
            .map_err(|e| e.to_string())
    }
}

/// Date-time text in nanoseconds since the epoch: RFC 3339 (`YYYY-MM-DD`,
/// `T`, `HH:MM:SS` with an optional fraction, `Z` or `±HH:MM`), or the same
/// without an offset, which counts as UTC. A leap second (`:60`) counts as
/// `:59`.
fn epoch_nanos(text: &str) -> Option<i128> {
    let text = text.trim();
    let (day, clock) = text.split_once(['T', 't'])?;
    let offset = clock.contains(['Z', 'z', '+', '-']);
    let clock_ok = if offset {
        time(clock)
    } else {
        time(&format!("{clock}Z"))
    };
    if !date(day) || !clock_ok {
        return None;
    }
    let at = if offset {
        text.parse::<Timestamp>().ok()?
    } else {
        TimeZone::UTC
            .to_timestamp(text.parse::<Civil>().ok()?)
            .ok()?
    };
    Some(at.as_nanosecond())
}

#[cfg(test)]
mod tests {
    #[test]
    fn calendar() {
        assert!(super::date("2024-02-29") && !super::date("2023-02-29"));
        assert!(super::time("12:30:00Z") && super::time("12:30:00.123+01:00"));
        assert!(!super::time("24:00:00Z") && !super::time("12:30Z"));
    }

    use decyra_sdk::FieldType;
    use serde_json::json;

    /// 2026-03-01T00:00:00Z is 1'772'323'200 s (20'513 days since 1970).
    const MARCH: i64 = 1_772_323_200;

    #[test]
    fn timestamps_become_epoch_seconds_or_milliseconds() {
        let cases = [
            ("2026-03-01T00:00:00Z", MARCH, MARCH * 1_000),
            ("2026-03-01t00:00:00z", MARCH, MARCH * 1_000),
            ("2026-03-01T00:00:00", MARCH, MARCH * 1_000),
            ("2026-03-01T01:30:00+01:30", MARCH, MARCH * 1_000),
            ("2026-02-28T22:00:00-02:00", MARCH, MARCH * 1_000),
            ("2026-03-01T00:00:01.999Z", MARCH + 1, MARCH * 1_000 + 1_999),
            (
                "2026-03-01T00:00:00.123456789+00:00",
                MARCH,
                MARCH * 1_000 + 123,
            ),
            ("1969-12-31T23:59:59.5Z", -1, -500),
            (" 1970-01-01T00:00:00Z ", 0, 0),
            ("2026-02-28T23:59:60Z", MARCH - 1, (MARCH - 1) * 1_000),
        ];
        for (text, seconds, millis) in cases {
            let value = json!(text);
            let convert = |form| super::DateTime.convert(&value, form);
            assert_eq!(convert("epochSeconds"), Ok(json!(seconds)), "{text}");
            assert_eq!(convert("epochMillis"), Ok(json!(millis)), "{text}");
        }
    }

    #[test]
    fn other_text_is_no_epoch_time() {
        let bad = [
            json!("2026-02-30T00:00:00Z"),
            json!("2026-03-01"),
            json!("2026-03-01T25:00:00Z"),
            json!("2026-03-01T00:00:00+25:00"),
            json!("2026-03-01T00:00Z"),
            json!("2026-03-01T01:00:00+0100"),
            json!("soon"),
            json!(MARCH),
        ];
        for value in bad {
            let converted = super::DateTime.convert(&value, "epochSeconds");
            assert!(converted.is_err(), "{value}");
        }
    }
}
