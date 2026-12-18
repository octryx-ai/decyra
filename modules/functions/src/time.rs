//! UTC time as milliseconds since the Unix epoch; offsets of IANA time
//! zones from the bundled time zone database (same on every host).

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use rhai::{Engine, INT};

use crate::{Result, error};

pub(crate) fn register(engine: &mut Engine) {
    engine
        .register_fn("now_ms", || Timestamp::now().as_millisecond())
        .register_fn("parse_time", parse_time)
        .register_fn("format_time", |ms: INT| -> Result<String> {
            Ok(format!("{:.3}", timestamp("format_time", ms)?))
        })
        .register_fn("day_of_week", |ms: INT| -> Result<INT> {
            let weekday = utc("day_of_week", ms)?.weekday();
            Ok(INT::from(weekday.to_monday_one_offset()))
        })
        .register_fn("hour_of_day", |ms: INT| -> Result<INT> {
            Ok(INT::from(utc("hour_of_day", ms)?.hour()))
        })
        .register_fn("date_of", |ms: INT| -> Result<String> {
            Ok(utc("date_of", ms)?.date().to_string())
        })
        .register_fn("tz_offset_minutes", tz_offset_minutes);
}

/// The UTC offset of `zone` (e.g. `Europe/Zurich`) at `ms`, in minutes.
fn tz_offset_minutes(zone: &str, ms: INT) -> Result<INT> {
    let zone = TimeZone::get(zone).map_err(|e| error("tz_offset_minutes", e))?;
    let offset = zone.to_offset(timestamp("tz_offset_minutes", ms)?);
    Ok(INT::from(offset.seconds() / 60))
}

fn parse_time(text: &str) -> Result<INT> {
    let at: Timestamp = text
        .parse()
        .map_err(|e| error("parse_time", format!("not an RFC 3339 timestamp ({e})")))?;
    Ok(at.as_millisecond())
}

fn timestamp(name: &str, ms: INT) -> Result<Timestamp> {
    Timestamp::from_millisecond(ms).map_err(|e| error(name, e).into())
}

/// The UTC date and time of `ms`.
fn utc(name: &str, ms: INT) -> Result<DateTime> {
    Ok(TimeZone::UTC.to_datetime(timestamp(name, ms)?))
}
