//! `FIRST_WHERE`, `ROWS_WHERE`, `FIRST`, `LAST`, `COMPACT`, `WITHOUT_KEYS`, `KEEP_KEYS`:
//! rows and records picked by value, what lambdas over `FILTER` and
//! `ENTRIES` did. Rows are a list of records or a matrix (its rows as
//! records); `=` and the order comparisons are the formula's own (blank
//! equals only blank), except that values of different kinds (text and
//! number) do not match instead of failing: a lookup never fails a run on
//! odd data.

use std::cmp::Ordering;

use decyra_values::{as_array, as_map};
use rhai::{Array, Dynamic, Engine, ImmutableString, Map};

use super::Res;
use crate::runtime::{fail, kind};
use crate::values::{count, get, items};

/// `FIRST_WHERE(rows, field, value, …)`: the first row whose every field
/// equals its value; blank when none.
fn first_where(args: Array) -> Res<Dynamic> {
    let mut args = args.into_iter();
    let rows = items(args.next().unwrap_or_default())?;
    let pairs: Vec<Dynamic> = args.collect();
    if pairs.is_empty() || !pairs.len().is_multiple_of(2) {
        return fail("FIRST_WHERE needs rows, then field, value pairs");
    }
    for row in rows {
        let mut all = true;
        for pair in pairs.chunks(2) {
            if !same(&get(&row, &pair[0]), &pair[1]) {
                all = false;
                break;
            }
        }
        if all {
            return Ok(row);
        }
    }
    Ok(Dynamic::UNIT)
}

/// `ROWS_WHERE(rows, field, op, value)`: the rows whose field satisfies
/// `op` against `value`, in order.
fn rows_where(rows: Dynamic, field: Dynamic, op: Dynamic, value: Dynamic) -> Res<Array> {
    let op = op
        .read_lock::<ImmutableString>()
        .map_or_else(String::new, |s| s.to_string());
    let mut out = Array::new();
    for row in items(rows)? {
        if holds(&get(&row, &field), &op, &value)? {
            out.push(row);
        }
    }
    Ok(out)
}

fn holds(cell: &Dynamic, op: &str, value: &Dynamic) -> Res<bool> {
    let text = |v: &Dynamic| decyra_values::loose::text(v).to_string();
    Ok(match op {
        "eq" => same(cell, value),
        "ne" => !same(cell, value),
        "lt" => ordered(cell, value, Ordering::is_lt),
        "le" => ordered(cell, value, Ordering::is_le),
        "gt" => ordered(cell, value, Ordering::is_gt),
        "ge" => ordered(cell, value, Ordering::is_ge),
        "in" | "notIn" => {
            let list = as_array(value).unwrap_or_default();
            let mut found = false;
            for v in &list {
                found |= same(cell, v);
            }
            found == (op == "in")
        }
        "contains" => !cell.is_unit() && text(cell).contains(&text(value)),
        "beginsWith" => !cell.is_unit() && text(cell).starts_with(&text(value)),
        "endsWith" => !cell.is_unit() && text(cell).ends_with(&text(value)),
        "blank" => cell.is_unit(),
        "notBlank" => !cell.is_unit(),
        other => {
            return fail(&format!(
                "ROWS_WHERE: no op '{other}' (eq, ne, lt, le, gt, ge, in, notIn, contains, beginsWith, endsWith, blank, notBlank)"
            ));
        }
    })
}

/// `=` without the error: values of different kinds are not equal.
fn same(a: &Dynamic, b: &Dynamic) -> bool {
    crate::runtime::equal(a, b, "").unwrap_or(false)
}

/// An order comparison without the error: values of different kinds do
/// not compare (false).
fn ordered(a: &Dynamic, b: &Dynamic, test: fn(Ordering) -> bool) -> bool {
    crate::runtime::order(a, b, "", test).unwrap_or(false)
}

/// The items of a list or the rows of a matrix; any other value has none.
fn some_items(x: Dynamic) -> Array {
    items(x).unwrap_or_default()
}

fn first(list: Dynamic) -> Dynamic {
    some_items(list).into_iter().next().unwrap_or_default()
}

fn last(list: Dynamic) -> Dynamic {
    some_items(list).pop().unwrap_or_default()
}

/// `COMPACT(value, [drop_empty])`: a record without its blank fields, a
/// list without its blank items; with `drop_empty` also without empty
/// lists and records. Blank gives an empty record.
fn compact(value: Dynamic, drop_empty: Dynamic) -> Res<Dynamic> {
    let drop_empty = drop_empty.as_bool().unwrap_or(false);
    let keep = |v: &Dynamic| {
        if drop_empty {
            count(v) > 0
        } else {
            !v.is_unit()
        }
    };
    if value.is_unit() {
        return Ok(Dynamic::from_map(Map::new()));
    }
    if let Some(record) = as_map(&value) {
        let kept: Map = record.into_iter().filter(|(_, v)| keep(v)).collect();
        return Ok(Dynamic::from_map(kept));
    }
    if let Some(list) = as_array(&value) {
        return Ok(Dynamic::from_array(
            list.into_iter().filter(|v| keep(v)).collect(),
        ));
    }
    fail(&format!(
        "COMPACT needs a record or a list, got {}",
        kind(&value)
    ))
}

/// `WITHOUT_KEYS(record, key, …)`: the record without the named fields; a
/// key is a text (with `*` and `?` as wildcards) or a list of texts.
fn without_keys(args: Array) -> Res<Dynamic> {
    let mut args = args.into_iter();
    let record = args.next().unwrap_or_default();
    let keys = key_texts(args);
    if record.is_unit() {
        return Ok(Dynamic::from_map(Map::new()));
    }
    let Some(map) = as_map(&record) else {
        return fail(&format!(
            "WITHOUT_KEYS needs a record, got {}",
            kind(&record)
        ));
    };
    let kept: Map = (map.into_iter())
        .filter(|(name, _)| !keys.iter().any(|k| wildcard(k, name)))
        .collect();
    Ok(Dynamic::from_map(kept))
}

/// `KEEP_KEYS(record, key, …)`: the record with only the named fields; a
/// key is a text (`*` and `?` wildcards) or a list of texts.
fn keep_keys(args: Array) -> Res<Dynamic> {
    let mut args = args.into_iter();
    let record = args.next().unwrap_or_default();
    let keys = key_texts(args);
    if record.is_unit() {
        return Ok(Dynamic::from_map(Map::new()));
    }
    let Some(map) = as_map(&record) else {
        return fail(&format!("KEEP_KEYS needs a record, got {}", kind(&record)));
    };
    let kept: Map = (map.into_iter())
        .filter(|(name, _)| keys.iter().any(|k| wildcard(k, name)))
        .collect();
    Ok(Dynamic::from_map(kept))
}

/// The texts of key arguments: each a text or a list of texts; blank ones
/// ignored.
fn key_texts(args: impl Iterator<Item = Dynamic>) -> Vec<String> {
    let mut keys = Vec::new();
    for key in args {
        if let Some(list) = as_array(&key) {
            let texts = list.iter().filter(|k| !k.is_unit());
            keys.extend(texts.map(|k| decyra_values::loose::text(k).to_string()));
        } else if !key.is_unit() {
            keys.push(decyra_values::loose::text(&key).to_string());
        }
    }
    keys
}

use crate::formatting::wildcard;

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_first_where", first_where)
        .register_fn("formula_rows_where", rows_where)
        .register_fn("formula_first", first)
        .register_fn("formula_last", last)
        .register_fn("formula_compact_value", compact)
        .register_fn("formula_without_keys", without_keys)
        .register_fn("formula_keep_keys", keep_keys);
}
