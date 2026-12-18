//! How a value reads as text or as a number where a model may choose the
//! form: the text of a number (Rust's shortest form or Python's `repr`)
//! and what a value that is no number counts as (NaN or 0).

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde::Deserialize;

use crate::read;

/// The text of a number that is no whole number below 1e15.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum NumberText {
    /// Rust's shortest form, never an exponent (`0.00001`, `10000000000000000`).
    #[default]
    Shortest,
    /// Python's `repr` (`1e-05`, `1e+16`, `1000000000000000.0`).
    Python,
}

/// What a value that is no number (missing, null, text that is no
/// number, a list) counts as where a number is read.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum NonNumber {
    /// NaN: every comparison false, skipped by `min` / `max`.
    #[default]
    Nan,
    /// 0.
    Zero,
}

/// The text form of a value (`read::text_into`) with the number form.
pub fn text_as(v: Option<&Dynamic>, form: NumberText, buf: &mut String) {
    read::text_into(v, buf);
    if form == NumberText::Shortest {
        return;
    }
    let Some(x) = v.and_then(|v| v.as_float().ok()) else {
        return;
    };
    #[allow(clippy::float_cmp)]
    if x == x.trunc() && x.abs() < 1e15 {
        return;
    }
    buf.clear();
    buf.push_str(&decyra_values::native::repr(x));
}

/// A value as a number: numbers as they are (NaN included), text trimmed
/// and parsed, booleans 1 / 0; anything else counts as `non`.
pub fn number_as(v: Option<&Dynamic>, non: NonNumber) -> f64 {
    let other = match non {
        NonNumber::Nan => f64::NAN,
        NonNumber::Zero => 0.0,
    };
    let Some(v) = v else { return other };
    if v.is_float() || v.is_int() {
        return read::number(v);
    }
    if let Ok(b) = v.as_bool() {
        return if b { 1.0 } else { 0.0 };
    }
    match crate::string_value(v) {
        Some(text) => text.trim().parse::<f64>().unwrap_or(other),
        None => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repr(x: f64) -> String {
        let mut s = String::new();
        text_as(Some(&Dynamic::from_float(x)), NumberText::Python, &mut s);
        s
    }

    #[test]
    fn python_number_text() {
        // Values as Python 3 prints them with `repr(x)`.
        assert_eq!(repr(1e-5), "1e-05");
        assert_eq!(repr(1e16), "1e+16");
        assert_eq!(repr(1.5e16), "1.5e+16");
        assert_eq!(repr(-2.5e-7), "-2.5e-07");
        assert_eq!(repr(1e15), "1000000000000000.0");
        assert_eq!(repr(0.0001), "0.0001");
        assert_eq!(repr(123.456), "123.456");
        assert_eq!(repr(1e100), "1e+100");
        assert_eq!(repr(3000.0), "3000"); // whole numbers below 1e15 stay integer text
        assert_eq!(repr(0.5), "0.5");
    }

    #[test]
    fn non_numbers_as_nan_or_zero() {
        let text = |s: &str| Dynamic::from(s.to_owned());
        assert!(number_as(Some(&text("abc")), NonNumber::Nan).is_nan());
        assert!(number_as(None, NonNumber::Nan).is_nan());
        assert_eq!(number_as(Some(&text("abc")), NonNumber::Zero), 0.0);
        assert_eq!(number_as(None, NonNumber::Zero), 0.0);
        assert_eq!(number_as(Some(&Dynamic::UNIT), NonNumber::Zero), 0.0);
        assert_eq!(number_as(Some(&text(" 2.5 ")), NonNumber::Zero), 2.5);
        assert_eq!(number_as(Some(&Dynamic::TRUE), NonNumber::Zero), 1.0);
        assert!(number_as(Some(&Dynamic::from_float(f64::NAN)), NonNumber::Zero).is_nan());
    }
}
