//! JSON text as Python writes it with `json.dumps(v, separators=(',', ':'))`
//! (`ensure_ascii`, NaN allowed): `py_json(v)` for a value, the keys of maps
//! and tables in their order (sorted), and `py_json(map, keys)` for an
//! object with these keys in this order (a missing one is `null`), as a
//! Python dict built in that order writes it.
//! Floats as `repr`, NaN and infinities as `NaN`, `Infinity`, `-Infinity`;
//! text outside ' '..'~' escaped, beyond U+FFFF as a surrogate pair.
//! [`value`] and [`literal`] are the same writer with `json.dumps`' own
//! separators `", "` and `": "` and `ensure_ascii` as a caller asks.

use std::fmt::Write as _;

use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, ImmutableString};

use super::python::repr;
use crate::table::{as_array, entries};

type Result<T> = std::result::Result<T, Box<EvalAltResult>>;

/// How `json.dumps` writes: what goes between items and between a key and
/// its value, and whether text outside ' '..'~' is escaped.
#[derive(Clone, Copy)]
pub struct Style {
    pub item: &'static str,
    pub key: &'static str,
    pub ascii: bool,
}

/// `json.dumps(v, separators=(',', ':'))` with `ensure_ascii`.
const COMPACT: Style = Style {
    item: ",",
    key: ":",
    ascii: true,
};

pub fn register(engine: &mut Engine) {
    engine
        .register_fn("py_json", |v: Dynamic| -> Result<String> {
            let mut out = String::new();
            dumps(&mut out, &v, COMPACT)?;
            Ok(out)
        })
        .register_fn("py_json", |v: Dynamic, keys: Array| object(&v, &keys));
}

/// `json.dumps(v, ensure_ascii=ascii)` of one value, with the separators
/// `json.dumps` uses by default.
pub fn value(v: &Dynamic, ascii: bool) -> std::result::Result<String, String> {
    let style = Style {
        item: ", ",
        key: ": ",
        ascii,
    };
    let mut out = String::new();
    dumps(&mut out, v, style).map_err(|e| e.to_string())?;
    Ok(out)
}

/// A JSON string literal as `json.dumps` writes it (`ensure_ascii=ascii`).
pub fn literal(s: &str, ascii: bool) -> String {
    let mut out = String::new();
    text(&mut out, s, ascii);
    out
}

fn object(v: &Dynamic, keys: &[Dynamic]) -> Result<String> {
    let fields = entries(v)
        .ok_or_else(|| format!("py_json takes a map with keys, not {}", v.type_name()))?;
    let mut out = String::from("{");
    for (i, key) in keys.iter().enumerate() {
        let key = key
            .read_lock::<ImmutableString>()
            .ok_or("py_json: keys must be texts")?;
        if i > 0 {
            out.push_str(COMPACT.item);
        }
        text(&mut out, &key, COMPACT.ascii);
        out.push_str(COMPACT.key);
        let value = fields.iter().find(|(k, _)| *k == *key).map(|(_, v)| v);
        dumps(&mut out, value.unwrap_or(&Dynamic::UNIT), COMPACT)?;
    }
    out.push('}');
    Ok(out)
}

fn dumps(out: &mut String, v: &Dynamic, style: Style) -> Result<()> {
    if v.is_unit() {
        out.push_str("null");
    } else if let Ok(b) = v.as_bool() {
        out.push_str(if b { "true" } else { "false" });
    } else if let Ok(i) = v.as_int() {
        let _ = write!(out, "{i}");
    } else if let Ok(x) = v.as_float() {
        out.push_str(&float(x));
    } else if let Some(s) = v.read_lock::<ImmutableString>() {
        text(out, &s, style.ascii);
    } else if let Ok(c) = v.as_char() {
        text(out, c.encode_utf8(&mut [0; 4]), style.ascii);
    } else if let Some(fields) = entries(v) {
        out.push('{');
        for (i, (k, v)) in fields.iter().enumerate() {
            if i > 0 {
                out.push_str(style.item);
            }
            text(out, k, style.ascii);
            out.push_str(style.key);
            dumps(out, v, style)?;
        }
        out.push('}');
    } else if let Some(items) = as_array(v) {
        out.push('[');
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push_str(style.item);
            }
            dumps(out, item, style)?;
        }
        out.push(']');
    } else {
        return Err(format!("py_json cannot write {}", v.type_name()).into());
    }
    Ok(())
}

fn float(x: FLOAT) -> String {
    match x {
        _ if x.is_nan() => "NaN".into(),
        _ if x.is_infinite() => (if x > 0.0 { "Infinity" } else { "-Infinity" }).into(),
        _ => repr(x),
    }
}

/// A JSON string literal with Python's escapes: `"` and `\`, the control
/// characters by name, and with `ascii` everything outside ' '..'~' as
/// `\uXXXX` (beyond U+FFFF as a surrogate pair); without it only the
/// control characters below ' '.
fn text(out: &mut String, s: &str, ascii: bool) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ if !ascii && c >= ' ' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}
