//! UBJSON (Universal Binary JSON, draft 12), the binary model format of
//! `XGBoost` (`*.ubj`): read through serde like JSON (into the booster's
//! typed parts, or a JSON value), so both evaluate alike. `XGBoost` writes its numbers as `f32` (`d`) and
//! integers, typed arrays (`[$d#…`) and keys with an integer length. The
//! writer (for `decyra bundle compact`) is meant for boosters: every
//! non-integer number is written as `f32`, which is what a booster holds.

use serde::de::DeserializeOwned;
use serde_json::{Number, Value};

mod de;

/// The document in `bytes` as a JSON value (NaN and infinities as `null`).
pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    from_slice(bytes)
}

/// The document in `bytes` read straight into `T`, without a value tree.
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    de::from_slice(bytes)
}

/// UBJSON of a booster document: non-integers as `f32`, arrays of numbers
/// typed (`$d`, `$U`, `$l`, `$L`), containers with counts.
pub fn write(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    put(value, &mut out);
    out
}

fn put(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Null => out.push(b'Z'),
        Value::Bool(b) => out.push(if *b { b'T' } else { b'F' }),
        Value::Number(n) => match n.as_i64() {
            Some(i) => int(i, out),
            None => float32(n, out),
        },
        Value::String(s) => {
            out.push(b'S');
            text(s, out);
        }
        Value::Array(items) => list(items, out),
        Value::Object(map) => {
            out.extend_from_slice(b"{#");
            int(i64::try_from(map.len()).unwrap_or(i64::MAX), out);
            for (key, value) in map {
                text(key, out);
                put(value, out);
            }
        }
    }
}

fn text(s: &str, out: &mut Vec<u8>) {
    int(i64::try_from(s.len()).unwrap_or(i64::MAX), out);
    out.extend_from_slice(s.as_bytes());
}

#[allow(clippy::cast_possible_truncation)]
fn float32(n: &Number, out: &mut Vec<u8>) {
    out.push(b'd');
    out.extend_from_slice(&(n.as_f64().unwrap_or(f64::NAN) as f32).to_be_bytes());
}

fn int(i: i64, out: &mut Vec<u8>) {
    if let Ok(v) = u8::try_from(i) {
        out.push(b'U');
        out.push(v);
    } else if let Ok(v) = i32::try_from(i) {
        out.push(b'l');
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        out.push(b'L');
        out.extend_from_slice(&i.to_be_bytes());
    }
}

/// A list of numbers typed by its widest member, anything else plain.
#[allow(clippy::cast_possible_truncation)]
fn list(items: &[Value], out: &mut Vec<u8>) {
    let ints: Option<Vec<i64>> = items.iter().map(Value::as_i64).collect();
    let numbers = !items.is_empty() && items.iter().all(Value::is_number);
    let kind = match &ints {
        Some(v) if numbers && v.iter().all(|&i| u8::try_from(i).is_ok()) => Some(b'U'),
        Some(v) if numbers && v.iter().all(|&i| i32::try_from(i).is_ok()) => Some(b'l'),
        Some(_) if numbers => Some(b'L'),
        _ if numbers => Some(b'd'),
        _ => None,
    };
    out.push(b'[');
    if let Some(kind) = kind {
        out.extend_from_slice(&[b'$', kind]);
    }
    out.push(b'#');
    int(i64::try_from(items.len()).unwrap_or(i64::MAX), out);
    for item in items {
        match (kind, item) {
            (Some(b'd'), Value::Number(n)) => {
                out.extend_from_slice(&(n.as_f64().unwrap_or(f64::NAN) as f32).to_be_bytes());
            }
            (Some(b'U'), _) => out.push(u8::try_from(item.as_i64().unwrap_or(0)).unwrap_or(0)),
            (Some(b'l'), _) => {
                let i = i32::try_from(item.as_i64().unwrap_or(0)).unwrap_or(0);
                out.extend_from_slice(&i.to_be_bytes());
            }
            (Some(_), _) => out.extend_from_slice(&item.as_i64().unwrap_or(0).to_be_bytes()),
            (None, _) => put(item, out),
        }
    }
}
