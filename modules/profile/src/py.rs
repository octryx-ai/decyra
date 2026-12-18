//! JSON value arithmetic and ordering with the semantics of the reference
//! format: integers stay integers, numbers compare by value, strings by code
//! point, `max`/`min` keep the first argument on a tie.

use std::cmp::Ordering;
use std::fmt::Write as _;

use serde_json::{Number, Value};

pub fn add(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) if x.checked_add(y).is_some() => Value::from(x + y),
            _ => float(x.as_f64().unwrap_or(0.0) + y.as_f64().unwrap_or(0.0)),
        },
        _ => Value::Null,
    }
}

pub fn float(f: f64) -> Value {
    Number::from_f64(f).map_or(Value::Null, Value::Number)
}

pub fn cmp(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => x
                .as_f64()
                .partial_cmp(&y.as_f64())
                .unwrap_or(Ordering::Equal),
        },
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Array(x), Value::Array(y)) => {
            for (p, q) in x.iter().zip(y) {
                let order = cmp(p, q);
                if order != Ordering::Equal {
                    return order;
                }
            }
            x.len().cmp(&y.len())
        }
        _ => Ordering::Equal,
    }
}

/// A time as a whole number (`i64`), so that times compare exactly: a
/// number with a fraction is cut toward zero; `None` for anything else
/// (not a number, or outside `i64`).
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub fn time(value: &Value) -> Option<Value> {
    if let Some(t) = value.as_i64() {
        return Some(Value::from(t));
    }
    let t = value.as_f64()?.trunc();
    (t.is_finite() && t >= i64::MIN as f64 && t < i64::MAX as f64).then(|| Value::from(t as i64))
}

/// `max(a, b)`: `a` unless `b` is strictly larger.
pub fn max<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if cmp(b, a) == Ordering::Greater { b } else { a }
}

/// `min(a, b)`: `a` unless `b` is strictly smaller.
pub fn min<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if cmp(b, a) == Ordering::Less { b } else { a }
}

/// `None`-aware min/max: a missing side yields the other.
pub fn low(a: &Value, b: &Value) -> Value {
    if a.is_null() {
        b.clone()
    } else if b.is_null() {
        a.clone()
    } else {
        min(a, b).clone()
    }
}

pub fn high(a: &Value, b: &Value) -> Value {
    if a.is_null() {
        b.clone()
    } else if b.is_null() {
        a.clone()
    } else {
        max(a, b).clone()
    }
}

/// Python's `round()`: halves go to the even neighbour.
#[allow(clippy::cast_possible_truncation)]
pub fn round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// Python's `repr()` of a decoded JSON value; used only to break ties.
pub fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) if n.is_f64() => float_repr(n.as_f64().unwrap_or(0.0)),
        Value::Number(n) => n.to_string(),
        Value::String(s) => string_repr(s),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => {
            let entries: Vec<_> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", string_repr(k), repr(v)))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
    }
}

/// Shortest round-trip digits, fixed notation for exponents -4..16 as Python does.
fn float_repr(f: f64) -> String {
    if !f.is_finite() {
        return if f.is_nan() {
            "nan".into()
        } else if f > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..16).contains(&exp) {
        let fixed = format!("{f}");
        if fixed.contains('.') {
            fixed
        } else {
            format!("{fixed}.0")
        }
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp.abs())
    }
}

fn string_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}
