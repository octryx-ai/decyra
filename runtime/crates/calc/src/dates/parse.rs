//! Resolve UTC timestamps using strict, smart or lenient calendar rules.
use super::{Parts, Res, Tok, fail, tokens};
use crate::arithmetic::days_from_civil;
use decyra_values::DecyraValue as V;

#[derive(Clone, Default)]
struct Got {
    y: Option<i64>,
    mo: Option<i64>,
    d: Option<i64>,
    h: Option<i64>,
    mi: Option<i64>,
    s: Option<i64>,
    micros: i64,
    offset: i64,
}

#[derive(Clone, Copy)]
enum Resolve {
    Strict,
    Smart,
    Lenient,
}

pub(crate) fn parse_date(text: Option<&str>, pattern: &str, resolve: &str) -> Res<V> {
    let style = match resolve {
        "strict" => Resolve::Strict,
        "smart" => Resolve::Smart,
        "lenient" => Resolve::Lenient,
        _ => return fail("PARSE_DATE: resolve is \"strict\", \"smart\" or \"lenient\""),
    };
    let toks = if pattern == "iso" {
        iso()
    } else {
        tokens(pattern, "PARSE_DATE")?
    };
    let Some(text) = text else {
        return Ok(V::Blank);
    };
    let chars: Vec<char> = text.chars().collect();
    let flat: Vec<&Tok> = toks.iter().collect();
    let found = matches(&flat, &chars, 0, Got::default());
    Ok(found
        .and_then(|g| seconds(&g, style))
        .map_or(V::Blank, |(whole, micros)| {
            if micros == 0 {
                V::Int(whole)
            } else {
                #[allow(clippy::cast_precision_loss)]
                V::Float(whole as f64 + micros as f64 / 1e6)
            }
        }))
}

/// `iso`: `yyyy-MM-dd`, `T` and a space each optional, `HH:mm:ss`, an
/// optional fraction, an optional `Z` or `±HH[:]MM`.
fn iso() -> Vec<Tok> {
    let f = |c, n| Tok::Field(c, n);
    let lit = |s: &str| Tok::Lit(s.into());
    vec![
        f('y', 4),
        lit("-"),
        f('M', 2),
        lit("-"),
        f('d', 2),
        Tok::Opt(vec![lit("T")]),
        Tok::Opt(vec![lit(" ")]),
        f('H', 2),
        lit(":"),
        f('m', 2),
        lit(":"),
        f('s', 2),
        Tok::Opt(vec![lit("."), f('S', 0)]),
        Tok::Opt(vec![f('X', 0)]),
    ]
}

/// The pieces `toks` matched against all of `text` from `at`.
fn matches(toks: &[&Tok], text: &[char], at: usize, got: Got) -> Option<Got> {
    let Some((first, rest)) = toks.split_first() else {
        return (at == text.len()).then_some(got);
    };
    match first {
        Tok::Lit(l) => {
            let l: Vec<char> = l.chars().collect();
            (text[at..].starts_with(&l))
                .then(|| matches(rest, text, at + l.len(), got))
                .flatten()
        }
        Tok::Opt(inner) => {
            let with: Vec<&Tok> = inner.iter().chain(rest.iter().copied()).collect();
            matches(&with, text, at, got.clone()).or_else(|| matches(rest, text, at, got))
        }
        Tok::Field(c, n) => {
            let (next, got) = field(*c, *n, text, at, got)?;
            matches(rest, text, next, got)
        }
    }
}

/// One field read at `at`: digits (a fixed count, or 1–2 for one letter;
/// the fraction any count with `S` of `iso`), or an offset.
fn field(c: char, n: usize, text: &[char], at: usize, mut got: Got) -> Option<(usize, Got)> {
    if matches!(c, 'x' | 'X') {
        return offset(c, n, text, at, got);
    }
    let digits = text[at..]
        .iter()
        .take_while(|ch| ch.is_ascii_digit())
        .count();
    let take = match (c, n) {
        // At most nine fraction digits (nanoseconds), as Java.
        ('S', 0) if (1..=9).contains(&digits) => digits,
        (_, 1) if digits > 0 => digits.min(if c == 'y' { 9 } else { 2 }),
        _ if digits >= n && n > 0 => n,
        _ => return None,
    };
    let text_digits: String = text[at..at + take].iter().collect();
    let value: i64 = if c == 'S' {
        let six: String = text_digits
            .chars()
            .chain(std::iter::repeat('0'))
            .take(6)
            .collect();
        six.parse().ok()?
    } else {
        text_digits.parse().ok()?
    };
    match c {
        'y' if n == 2 => got.y = Some(2000 + value),
        // There is no year 0 (Java's year of era starts at 1).
        'y' if value == 0 => return None,
        'y' => got.y = Some(value),
        'M' => got.mo = Some(value),
        'd' => got.d = Some(value),
        'H' => got.h = Some(value),
        'm' => got.mi = Some(value),
        's' => got.s = Some(value),
        _ => got.micros = value,
    }
    Some((at + take, got))
}

/// `Z` (with `X`), or `±HH` with `[:]MM`: `xx`/`XX` without a colon,
/// `xxx`/`XXX` with one, `iso` (count 0) either.
fn offset(c: char, n: usize, text: &[char], at: usize, mut got: Got) -> Option<(usize, Got)> {
    if c == 'X' && text.get(at) == Some(&'Z') {
        return Some((at + 1, got));
    }
    let sign = match text.get(at)? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let two = |i: usize| -> Option<i64> {
        let s: String = text.get(i..i + 2)?.iter().collect();
        s.chars()
            .all(|ch| ch.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    let hours = two(at + 1)?;
    let colon = text.get(at + 3) == Some(&':');
    let (minutes, end) = match (n, colon) {
        (1, _) => (0, at + 3),
        (0 | 2, false) => (two(at + 3)?, at + 5),
        (0 | 3, true) => (two(at + 4)?, at + 6),
        _ => return None,
    };
    // Java's limits: minutes below 60, at most ±18:00.
    if minutes > 59 || hours * 3600 + minutes * 60 > 18 * 3600 {
        return None;
    }
    got.offset = sign * (hours * 3600 + minutes * 60);
    Some((end, got))
}

/// (whole seconds, microseconds) of what was read; `None` for a date or
/// time out of range under `style`.
fn seconds(g: &Got, style: Resolve) -> Option<(i64, i64)> {
    let p = Parts {
        y: g.y.unwrap_or(1970),
        mo: g.mo.unwrap_or(1),
        d: g.d.unwrap_or(1),
        h: g.h.unwrap_or(0),
        mi: g.mi.unwrap_or(0),
        s: g.s.unwrap_or(0),
        micros: g.micros,
    };
    let (days, time) = match style {
        Resolve::Strict => strict(&p)?,
        Resolve::Smart => smart(&p)?,
        Resolve::Lenient => lenient(&p),
    };
    Some((days * 86_400 + time - g.offset, p.micros))
}

fn days_in(y: i64, mo: i64) -> Option<i64> {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    days.get(usize::try_from(mo - 1).ok()?).copied()
}

/// Every field in range, the day within its month.
fn strict(p: &Parts) -> Option<(i64, i64)> {
    let day_ok = p.d >= 1 && p.d <= days_in(p.y, p.mo)?;
    if !day_ok || p.h > 23 || p.mi > 59 || p.s > 59 {
        return None;
    }
    Some((
        days_from_civil(p.y, p.mo, p.d),
        p.h * 3600 + p.mi * 60 + p.s,
    ))
}

/// As `strict`, but a day 1–31 past the month's end is its last day and
/// `24:00:00` (no fraction) is midnight of the next day.
fn smart(p: &Parts) -> Option<(i64, i64)> {
    let last = days_in(p.y, p.mo)?;
    if !(1..=31).contains(&p.d) || p.mi > 59 || p.s > 59 {
        return None;
    }
    let midnight = p.h == 24 && p.mi == 0 && p.s == 0 && p.micros == 0;
    if p.h > 23 && !midnight {
        return None;
    }
    let days = days_from_civil(p.y, p.mo, p.d.min(last)) + i64::from(midnight);
    let h = if midnight { 0 } else { p.h };
    Some((days, h * 3600 + p.mi * 60 + p.s))
}

/// Months past 12 (or 0) move the year, days past the month (or 0) the
/// month, hours, minutes and seconds the day.
fn lenient(p: &Parts) -> (i64, i64) {
    let months = p.y * 12 + p.mo - 1;
    let (y, mo) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    let days = days_from_civil(y, mo, 1) + p.d - 1;
    (days, p.h * 3600 + p.mi * 60 + p.s)
}
