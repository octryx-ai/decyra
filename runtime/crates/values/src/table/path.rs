//! Tolerant reading of JSON documents (requests as clients send them):
//! `value_at(doc, "a.b.c", aliases)` is the value at a dotted path, `()`
//! when a part is missing; a part that is missing or null is also looked up
//! under its alias (`aliases[part]`, a map or table, `()` for none).
//! `text_at(doc, path, aliases)` is that value as trimmed text: text as it
//! is, numbers as Python's `str()`, booleans as `true` / `false`; `()` when
//! missing, empty, a map or a list.

use rhai::{Dynamic, Engine, EvalAltResult, ImmutableString};

use super::{Node, Table};

type Result<T> = std::result::Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut Engine) {
    engine
        .register_fn("value_at", |doc: Dynamic, path: &str, aliases: Dynamic| {
            value_at(&doc, path, &aliases)
        })
        .register_fn("text_at", |doc: Dynamic, path: &str, aliases: Dynamic| {
            text_at(&doc, path, &aliases)
        });
}

fn value_at(doc: &Dynamic, path: &str, aliases: &Dynamic) -> Dynamic {
    let mut value = doc.clone();
    for part in path.split('.') {
        if !is_map(&value) {
            return Dynamic::UNIT;
        }
        let found = field(&value, part);
        value = if found.is_unit() {
            let alias = field(aliases, part);
            match alias.read_lock::<ImmutableString>() {
                Some(name) => field(&value, &name),
                None => field(&value, part),
            }
        } else {
            found
        };
    }
    value
}

fn text_at(doc: &Dynamic, path: &str, aliases: &Dynamic) -> Result<Dynamic> {
    let v = value_at(doc, path, aliases);
    if v.is_unit() || is_map(&v) || crate::table::as_array(&v).is_some() {
        return Ok(Dynamic::UNIT);
    }
    let text = match v.as_bool() {
        Ok(b) => (if b { "true" } else { "false" }).to_owned(),
        Err(_) => crate::ieee::py_text(&v)?,
    };
    let trimmed = text.trim();
    Ok(if trimmed.is_empty() {
        Dynamic::UNIT
    } else {
        trimmed.into()
    })
}

fn is_map(v: &Dynamic) -> bool {
    match v.read_lock::<Table>() {
        Some(t) => matches!(&*t.0, Node::Record(_)),
        None => v.is_map(),
    }
}

/// `v[key]` of a map or map table; `()` when absent or not a map.
fn field(v: &Dynamic, key: &str) -> Dynamic {
    if let Some(t) = v.read_lock::<Table>() {
        return t.get(key);
    }
    v.read_lock::<rhai::Map>()
        .and_then(|m| m.get(key).cloned())
        .unwrap_or(Dynamic::UNIT)
}
