//! `DATE`, `YEAR`, `MONTH`, `DAY`, `HOUR`, `MINUTE`, `SECOND`, `WEEKDAY`, `DAYS_BETWEEN` on
//! epoch seconds, `UTC`, proleptic Gregorian calendar.

use rhai::{Dynamic, Engine, INT};

use super::{Res, finite, number, whole};
use crate::runtime::fail;

const SECS_PER_DAY: INT = 86_400;

/// (year, month, day, seconds of the day) of epoch seconds.
#[allow(clippy::cast_possible_truncation)]
fn civil(time: &Dynamic, what: &str) -> Res<(INT, INT, INT, INT)> {
    let secs = number(time, what)?;
    if !secs.is_finite() || secs.abs() > 1e14 {
        return fail(&format!("{what} needs epoch seconds"));
    }
    let secs = secs.floor() as INT;
    let (year, month, day) = civil_days(secs.div_euclid(SECS_PER_DAY));
    Ok((year, month, day, secs.rem_euclid(SECS_PER_DAY)))
}

pub(super) use crate::arithmetic::{civil_days, days_from_civil};
fn date(year: Dynamic, month: Dynamic, day: Dynamic) -> Res<INT> {
    let year = whole(&year, "DATE")?;
    let (month, day) = (whole(&month, "DATE")?, whole(&day, "DATE")?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return fail("DATE needs a month 1-12 and a day 1-31");
    }
    Ok(days_from_civil(year, month, day) * SECS_PER_DAY)
}

fn weekday(time: Dynamic) -> Res<INT> {
    let (year, month, day, _) = civil(&time, "WEEKDAY")?;
    Ok((days_from_civil(year, month, day) + 3).rem_euclid(7) + 1)
}

fn start_of_day(time: Dynamic) -> Res<INT> {
    let secs = number(&time, "START_OF_DAY")?;
    if !secs.is_finite() || secs.abs() > 1e14 {
        return fail("START_OF_DAY needs epoch seconds");
    }
    #[allow(clippy::cast_possible_truncation)]
    let secs = secs.floor() as INT;
    Ok(secs.div_euclid(SECS_PER_DAY) * SECS_PER_DAY)
}

fn days_between(start: Dynamic, end: Dynamic) -> Res<INT> {
    let (start, end) = (
        number(&start, "DAYS_BETWEEN")?,
        number(&end, "DAYS_BETWEEN")?,
    );
    let days = finite(((end - start) / 86_400.0).floor(), "DAYS_BETWEEN")?;
    #[allow(clippy::cast_possible_truncation)]
    Ok(days as INT)
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_date", date)
        .register_fn("formula_year", |t: Dynamic| civil(&t, "YEAR").map(|c| c.0))
        .register_fn("formula_month", |t: Dynamic| {
            civil(&t, "MONTH").map(|c| c.1)
        })
        .register_fn("formula_day", |t: Dynamic| civil(&t, "DAY").map(|c| c.2))
        .register_fn("formula_hour", |t: Dynamic| {
            civil(&t, "HOUR").map(|c| c.3 / 3600)
        })
        .register_fn("formula_minute", |t: Dynamic| {
            civil(&t, "MINUTE").map(|c| c.3 % 3600 / 60)
        })
        .register_fn("formula_second", |t: Dynamic| {
            civil(&t, "SECOND").map(|c| c.3 % 60)
        })
        .register_fn("formula_weekday", weekday)
        .register_fn("formula_start_of_day", start_of_day)
        .register_fn("formula_days_between", days_between);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for days in [-800_000, -1, 0, 59, 60, 11_016, 20_000, 2_932_896] {
            let time = Dynamic::from_int(days * SECS_PER_DAY + 3_725);
            let (year, month, day, secs) = civil(&time, "t").unwrap();
            assert_eq!(days_from_civil(year, month, day), days);
            assert_eq!(secs, 3_725);
        }
    }
}
