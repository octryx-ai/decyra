//! Python-compatible formatting for script values.

use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, INT, ImmutableString};

use crate::table::{as_array, as_map};

type Result<T> = std::result::Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut Engine) {
    engine
        .register_fn("py_truthy", |v: Dynamic| truthy(&v))
        .register_fn("py_str", |v: Dynamic| text(&v))
        .register_fn("py_str_all", |values: Dynamic| all(&values))
        .register_fn("py_format", |x: FLOAT, spec: &str| format(x, spec))
        // Python formats an int with `e`, `f` or `g` as the float nearest to it.
        .register_fn("py_format", |x: INT, spec: &str| {
            #[allow(clippy::cast_precision_loss)]
            format(x as FLOAT, spec)
        });
}

/// Python's `bool(v)`.
fn truthy(v: &Dynamic) -> bool {
    if v.is_unit() {
        return false;
    }
    if let Ok(b) = v.as_bool() {
        return b;
    }
    if let Ok(i) = v.as_int() {
        return i != 0;
    }
    if let Ok(x) = v.as_float() {
        return x != 0.0;
    }
    if let Some(text) = v.read_lock::<ImmutableString>() {
        return !text.is_empty();
    }
    if let Some(map) = as_map(v) {
        return !map.is_empty();
    }
    as_array(v).is_none_or(|items| !items.is_empty())
}

/// `str(v)` of a single value: `None`, `True`/`False`, ints, floats, text.
pub fn text(v: &Dynamic) -> Result<String> {
    if let Ok(x) = v.as_float() {
        return Ok(repr(x));
    }
    if let Ok(i) = v.as_int() {
        return Ok(i.to_string());
    }
    if let Ok(b) = v.as_bool() {
        return Ok(if b { "True" } else { "False" }.into());
    }
    if v.is_unit() {
        return Ok("None".into());
    }
    if let Some(s) = v.read_lock::<ImmutableString>() {
        return Ok(s.to_string());
    }
    if let Ok(c) = v.as_char() {
        return Ok(c.to_string());
    }
    Err(format!("py_str takes a single value, not {}", v.type_name()).into())
}

/// `str` of every value of an array, map or table, in the same shape; `()`
/// stays `()` (a missing value stays missing).
fn all(values: &Dynamic) -> Result<Dynamic> {
    let each = |v: &Dynamic| -> Result<Dynamic> {
        if v.is_unit() {
            Ok(Dynamic::UNIT)
        } else {
            text(v).map(Dynamic::from)
        }
    };
    if let Some(map) = as_map(values) {
        let mut out = rhai::Map::new();
        for (k, v) in map {
            out.insert(k, each(&v)?);
        }
        return Ok(out.into());
    }
    if let Some(items) = as_array(values) {
        return Ok(items.iter().map(each).collect::<Result<Array>>()?.into());
    }
    Err(format!(
        "py_str_all takes an array, map or table, not {}",
        values.type_name()
    )
    .into())
}

pub(super) use crate::native::format::repr;
use crate::native::format::{digits, push_exponent, special};

/// `format(x, spec)` for `[.precision](e|f|g)` and `""` (as `str`); the
/// precision defaults to 6.
pub(super) fn format(x: FLOAT, spec: &str) -> Result<String> {
    if spec.is_empty() {
        return Ok(repr(x));
    }
    let unsupported = || format!("py_format supports [.precision](e|f|g), not '{spec}'");
    let kind = spec.chars().last().unwrap_or_default();
    let precision = &spec[..spec.len() - kind.len_utf8()];
    let precision = match precision.strip_prefix('.') {
        None if precision.is_empty() => 6,
        Some(digits) if !digits.is_empty() && digits.len() <= 3 => {
            digits.parse::<usize>().map_err(|_| unsupported())?
        }
        _ => return Err(unsupported().into()),
    };
    match kind {
        'e' => Ok(exponential(x, precision)),
        'f' => Ok(decimals(x, precision)),
        'g' => Ok(general(x, precision)),
        _ => Err(unsupported().into()),
    }
}

/// Type `e`: one digit, `precision` decimals, exponent.
fn exponential(x: FLOAT, precision: usize) -> String {
    if !x.is_finite() {
        return special(x, "");
    }
    let text = format!("{x:.precision$e}");
    let (mantissa, exp) = text.split_once('e').unwrap_or((&text, "0"));
    let mut out = mantissa.to_owned();
    push_exponent(&mut out, exp.parse().unwrap_or(0));
    out
}

/// Type `f`: `precision` decimals.
fn decimals(x: FLOAT, precision: usize) -> String {
    if x.is_finite() {
        format!("{x:.precision$}")
    } else {
        special(x, "")
    }
}

/// Type `g`: `precision` significant digits, fixed for -4 <= exponent <
/// precision, else as `e`; trailing zeros and a bare point removed.
fn general(x: FLOAT, precision: usize) -> String {
    if !x.is_finite() || x == 0.0 {
        return special(x, "0");
    }
    let p = precision.max(1);
    let (_, exp) = digits(&format!("{:.*e}", p - 1, x.abs()));
    let p = i32::try_from(p).unwrap_or(i32::MAX);
    if (-4..p).contains(&exp) {
        let text = decimals(x, usize::try_from(p - 1 - exp).unwrap_or(0));
        trim(&text).to_owned()
    } else {
        let text = exponential(x, usize::try_from(p - 1).unwrap_or(0));
        let (mantissa, exp) = text.split_once('e').unwrap_or((&text, ""));
        format!("{}e{exp}", trim(mantissa))
    }
}

/// Without trailing zeros after a point, and without a bare point.
fn trim(text: &str) -> &str {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    }
}
