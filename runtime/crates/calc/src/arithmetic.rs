//! Shared decimal rounding and Gregorian calendar arithmetic.
/// 15 significant digits, as spreadsheets keep them, then rounded.
pub(crate) fn round_float(x: f64, digits: i64) -> f64 {
    let text = format!("{x:.14e}");
    let parsed = text.split_once('e').and_then(|(mantissa, exp)| {
        let m = mantissa.replace('.', "").parse::<i128>().ok()?;
        Some((m, exp.parse::<i64>().ok()? - 14))
    });
    match parsed.and_then(|(m, scale)| decimal(m, scale, digits)) {
        Some((m, scale)) => format!("{m}e{scale}").parse().unwrap_or(x),
        None => x,
    }
}

/// `m · 10^scale` rounded half away from zero to `digits` decimals, as
/// mantissa and scale; `None` when it has no more decimals than that.
pub(crate) fn decimal(m: i128, scale: i64, digits: i64) -> Option<(i128, i64)> {
    let drop = u32::try_from(-digits - scale).ok().filter(|&d| d > 0)?;
    let Some(p) = 10_i128.checked_pow(drop) else {
        return Some((0, -digits));
    };
    let q = (m.abs() + p / 2) / p;
    Some((if m < 0 { -q } else { q }, -digits))
}

pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}
