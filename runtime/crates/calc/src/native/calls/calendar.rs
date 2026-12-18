//! UTC calendar fields use epoch seconds. The run clock uses milliseconds.
use super::{Mode, ResultValue, V, finite, number, whole};
use crate::{
    arithmetic::{civil_days, days_from_civil},
    lexer::Op,
    native::operators,
};

const DAY: i64 = 86_400;

#[allow(clippy::cast_possible_truncation)]
pub(super) fn run(name: &str, args: &[V], mode: Mode, _: usize) -> ResultValue {
    if matches!(name, "FORMAT_DATE" | "PARSE_DATE") {
        return pattern(name, args);
    }
    let first = &args[0];
    let scale = duration(name);
    if scale != 0 {
        return operators::binary(Op::Mul, first, &V::Int(scale), mode, 0);
    }
    if name == "DATE" {
        return date(args);
    }
    let value = number(first)?;
    if name == "DAYS_BETWEEN" {
        return Ok(V::Int(
            finite(((number(&args[1])? - value) / 86_400.).floor())? as i64,
        ));
    }
    if finite(value)?.abs() > 1e14 {
        return Err("expected epoch seconds".into());
    }
    let seconds = value.floor() as i64;
    let days = seconds.div_euclid(DAY);
    let time = seconds.rem_euclid(DAY);
    let (year, month, day) = civil_days(days);
    Ok(V::Int(match name {
        "YEAR" => year,
        "MONTH" => month,
        "DAY" => day,
        "HOUR" => time / 3600,
        "MINUTE" => time % 3600 / 60,
        "SECOND" => time % 60,
        "WEEKDAY" => (days + 3).rem_euclid(7) + 1,
        "START_OF_DAY" => days * DAY,
        _ => return Err("unknown date function".into()),
    }))
}

fn date(args: &[V]) -> ResultValue {
    let (year, month, day) = (whole(&args[0])?, whole(&args[1])?, whole(&args[2])?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || year.unsigned_abs() > 300_000_000_000
    {
        return Err("date outside supported range".into());
    }
    days_from_civil(year, month, day)
        .checked_mul(DAY)
        .map(V::Int)
        .ok_or_else(|| "date overflow".into())
}

fn pattern(name: &str, args: &[V]) -> ResultValue {
    let pattern = super::string(&args[1])?;
    if pattern.len() > 256 || pattern.matches('[').count() > 12 {
        return Err(super::Fault::Limit("date pattern"));
    }
    let value = (!matches!(args[0], V::Blank)).then_some(&args[0]);
    if name == "FORMAT_DATE" {
        let seconds = value.map(number).transpose()?;
        Ok(crate::dates::format_date(seconds, pattern)?.map_or(V::Blank, |s| V::Text(s.into())))
    } else {
        let resolve = args.get(2).map_or(Ok("strict"), super::string)?;
        crate::dates::parse_date(value.map(super::string).transpose()?, pattern, resolve)
            .map_err(Into::into)
    }
}

fn duration(name: &str) -> i64 {
    match name {
        "MINUTES" => 60,
        "HOURS" => 3600,
        "DAYS" => DAY,
        "WEEKS" => 7 * DAY,
        _ => 0,
    }
}
