//! `FROM_ENTRIES`, `ENTRIES`, `KEYS`, `SET_FIELD`: records with computed
//! keys. A record keeps its fields sorted by name (a Rhai map), so entries
//! and keys come in that order.

use decyra_values::{as_array, as_map, loose};
use rhai::{Array, Dynamic, Engine, ImmutableString, Map};

use super::Res;
use crate::runtime::{fail, kind};

/// A key as `TO_TEXT` reads it; blank, or a value without text (a list, a
/// record), is no key.
fn key(x: &Dynamic, what: &str) -> Res<ImmutableString> {
    let text = if x.is_unit() {
        ImmutableString::new()
    } else {
        loose::text(x)
    };
    if text.is_empty() {
        return fail(&format!("{what} needs a key, got {}", blank_or(x)));
    }
    Ok(text)
}

fn blank_or(x: &Dynamic) -> &'static str {
    if x.is_string() { "empty text" } else { kind(x) }
}

/// A record by value: a Rhai map moved, a record table copied once.
fn record(x: Dynamic, what: &str) -> Res<Map> {
    if x.is_unit() {
        return Ok(Map::new());
    }
    if x.is_map() {
        return Ok(x.cast::<Map>());
    }
    as_map(&x).map_or_else(
        || fail(&format!("{what} needs a record, got {}", kind(&x))),
        Ok,
    )
}

fn from_entries(entries: Dynamic) -> Res<Map> {
    if entries.is_unit() {
        return Ok(Map::new());
    }
    let Some(entries) = as_array(&entries) else {
        return fail(&format!(
            "FROM_ENTRIES needs a list, got {}",
            kind(&entries)
        ));
    };
    let mut out = Map::new();
    for (i, entry) in entries.iter().enumerate() {
        let at = format!("FROM_ENTRIES: entry {}", i + 1);
        let pair = as_array(entry).filter(|p| p.len() == 2);
        let Some([k, v]) = pair.as_deref() else {
            return fail(&format!("{at} needs a list of [key, value]"));
        };
        out.insert(key(k, &at)?.into(), v.clone());
    }
    Ok(out)
}

fn entries(x: Dynamic) -> Res<Array> {
    let map = record(x, "ENTRIES")?;
    Ok(map
        .into_iter()
        .map(|(k, v)| Dynamic::from_array(vec![Dynamic::from(ImmutableString::from(k)), v]))
        .collect())
}

fn keys(x: Dynamic) -> Res<Array> {
    let map = record(x, "KEYS")?;
    Ok(map
        .into_keys()
        .map(|k| Dynamic::from(ImmutableString::from(k)))
        .collect())
}

fn set_field(x: Dynamic, k: Dynamic, value: Dynamic) -> Res<Map> {
    let mut map = record(x, "SET_FIELD")?;
    map.insert(key(&k, "SET_FIELD")?.into(), value);
    Ok(map)
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_from_entries", from_entries)
        .register_fn("formula_entries", entries)
        .register_fn("formula_keys", keys)
        .register_fn("formula_set_field", set_field);
}
