//! Text semantics of the block `fields` as `CPython` has them: the whitespace
//! set of `str.strip()`, `str.lower()` with the final-sigma rule,
//! `int()` and `float()` on text, SHA-256 as lowercase hex, and dates in
//! `YYYYMMDD` notation as epoch milliseconds (UTC).

use crate::tables::Fallible;

/// One part of a date format: a token or a literal character.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Part {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Literal(char),
}

/// A date format such as `YYYYMMDD` or `YYYY-MM-DD HH:mm:ss`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DateFormat(Vec<Part>);

const MILLIS_PER_DAY: f64 = 86_400_000.0;

/// The characters `str.strip()` takes off both ends: Unicode whitespace
/// and the four ASCII separators U+001C..U+001F, which Rust's
/// `char::is_whitespace` does not know.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()`.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Python's `str.lower()`: Unicode lowercase, with the final-sigma rule
/// (`ΑΣ` → `ας`). Case-ignorable characters next to a sigma are not looked
/// at (`CPython` does).
pub(crate) fn lower(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == 'Σ' && final_sigma(&chars, i) {
            out.push('ς');
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// True when the sigma at `i` ends a word: a cased character before it and
/// no cased character after it.
fn final_sigma(chars: &[char], i: usize) -> bool {
    let before = i > 0 && is_cased(chars[i - 1]);
    let after = chars.get(i + 1).is_some_and(|c| is_cased(*c));
    before && !after
}

fn is_cased(c: char) -> bool {
    c.is_lowercase() || c.is_uppercase()
}

/// Python's `str.upper()`.
pub(crate) fn upper(text: &str) -> String {
    text.to_uppercase()
}

/// Python's `int(text)`: surrounding whitespace, an optional sign and
/// decimal digits, single underscores between digits. Only ASCII digits and
/// values that fit `i64`; anything else is `None`.
pub(crate) fn parse_int(text: &str) -> Option<i64> {
    let text = strip(text);
    if !underscores_between_digits(text) {
        return None;
    }
    let digits: String = text.chars().filter(|c| *c != '_').collect();
    let (negative, rest) = split_sign(&digits);
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    rest.parse::<i64>()
        .ok()
        .map(|i| if negative { -i } else { i })
}

/// Python's `float(text)`: what `int()` allows plus a point, an exponent
/// and `inf` / `infinity` / `nan` (any case, with a sign). Anything else is
/// `None`.
pub(crate) fn parse_float(text: &str) -> Option<f64> {
    let text = strip(text);
    if !underscores_between_digits(text) {
        return None;
    }
    let plain: String = text.chars().filter(|c| *c != '_').collect();
    plain.parse::<f64>().ok()
}

/// The sign and the rest of a text (`+` / `-` or none).
fn split_sign(text: &str) -> (bool, &str) {
    match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    }
}

/// PEP 515: every underscore sits between two ASCII digits.
fn underscores_between_digits(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len()).all(|i| {
        chars[i] != '_'
            || (i > 0
                && chars[i - 1].is_ascii_digit()
                && chars.get(i + 1).is_some_and(char::is_ascii_digit))
    })
}

/// The first `n` characters of the SHA-256 of `text` as lowercase hex.
pub(crate) fn sha256(text: &str, n: usize) -> String {
    decyra_sdk::sha256_hex(text.as_bytes())
        .chars()
        .take(n)
        .collect()
}

impl DateFormat {
    /// The parts of a format: `YYYY`, `MM`, `DD`, `HH`, `mm`, `ss` and
    /// literal characters that are neither letters nor digits.
    pub(crate) fn parse(format: &str) -> Fallible<Self> {
        let mut parts = Vec::new();
        let mut rest = format;
        while let Some(c) = rest.chars().next() {
            let (part, used) = token(rest, c)?;
            parts.push(part);
            rest = &rest[used..];
        }
        if parts.is_empty() {
            return Err("format is empty".into());
        }
        Ok(Self(parts))
    }

    /// The date as epoch milliseconds (UTC), or `None` when the text does
    /// not spell one.
    pub(crate) fn millis(&self, text: &str) -> Option<i64> {
        let mut at = 0;
        let mut fields = [0i64; 6];
        for part in &self.0 {
            if let Part::Literal(c) = part {
                let rest = text.get(at..)?.strip_prefix(*c)?;
                at = text.len() - rest.len();
                continue;
            }
            let width = if *part == Part::Year { 4 } else { 2 };
            let digits = text.get(at..at + width)?;
            if !digits.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            fields[index_of(*part)] = digits.parse().ok()?;
            at += width;
        }
        (at == text.len()).then(|| civil(fields)).flatten()
    }
}

/// The token at the start of `rest` and its length.
fn token(rest: &str, c: char) -> Fallible<(Part, usize)> {
    let found = match rest.get(..4) {
        Some("YYYY") => return Ok((Part::Year, 4)),
        _ => match rest.get(..2) {
            Some("MM") => (Part::Month, 2),
            Some("DD") => (Part::Day, 2),
            Some("HH") => (Part::Hour, 2),
            Some("mm") => (Part::Minute, 2),
            Some("ss") => (Part::Second, 2),
            _ if c.is_ascii_alphanumeric() => {
                return Err(format!(
                    "'{rest}' is not a date format of YYYY, MM, DD, HH, mm, ss and literals"
                ));
            }
            _ => (Part::Literal(c), c.len_utf8()),
        },
    };
    Ok(found)
}

fn index_of(part: Part) -> usize {
    match part {
        Part::Year | Part::Literal(_) => 0,
        Part::Month => 1,
        Part::Day => 2,
        Part::Hour => 3,
        Part::Minute => 4,
        Part::Second => 5,
    }
}

/// Epoch milliseconds of a civil date in UTC; `None` for a date that is
/// not one (month 13, February 30 …).
fn civil(fields: [i64; 6]) -> Option<i64> {
    let [year, month, day, hour, minute, second] = fields;
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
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
    if !(1..=12).contains(&month)
        || !(1..=days[usize::try_from(month).ok()? - 1]).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000)
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Whole days between `date` (epoch milliseconds) and `reference`, rounded
/// down as Python's `//` does.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub(crate) fn days_before(date: i64, reference: f64) -> i64 {
    ((reference - date as f64) / MILLIS_PER_DAY).floor() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_text_semantics() {
        assert_eq!(strip("\u{1c} x \u{1f}"), "x");
        assert_eq!(lower("ΑΣ"), "ας");
        assert_eq!(lower("ΑΣΑ"), "ασα");
        assert_eq!(upper("Grüße"), "GRÜSSE");
        assert_eq!(parse_int(" 1_000 "), Some(1000));
        assert_eq!(parse_int("1__0"), None);
        assert_eq!(parse_float("1_000.50"), Some(1000.5));
        assert_eq!(parse_float("abc"), None);
        assert_eq!(parse_float("Infinity"), Some(f64::INFINITY));
        assert!(parse_float("-nan").is_some_and(f64::is_nan));
        assert_eq!(sha256("Ada", 8), "99a563ab");
        let day = DateFormat::parse("YYYYMMDD").unwrap();
        assert_eq!(day.millis("19700102"), Some(86_400_000));
        assert_eq!(day.millis("20240230"), None);
        assert_eq!(days_before(0, 86_400_000.0 * 2.5), 2);
    }
}
