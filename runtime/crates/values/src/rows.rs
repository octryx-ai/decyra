//! Profile fields as rows for `matrix(spec, rows)`: one list per row and no
//! map per row, in a fixed column order, newest first (on equal times the
//! larger key, the order the fields keep keys in). A missing or malformed
//! field gives no rows; an entry of the wrong shape is left out.
//!
//! - `outcome_rows(field)`: `outcomesByKey` as `[key, first, last, count,
//!   per outcome first, last, count, then each attribute's value]`.
//! - `recent_rows(field, columns)`: `recent` as `[t, id, payload[c] for c in columns]`.
//! - `bucket_rows(field)`: `bucketsByKey` as `[bucket_start, key, n, sums…, per outcome n, sums…]`
//!   (with `rowOrder: created` the row created last first within a bucket).
//! - `set_rows(field)`: the present keys of `keyedSet` as `[key, t, payload]`.
//! - `by_key_rows(field)`: `lastByKey` or `earliestByKey` (stored form) as `[key, t, value]`.

// Script functions: Rhai passes their arguments by value.
#![allow(clippy::needless_pass_by_value)]

use std::cmp::Ordering;

use crate::loose;
use rhai::{Array, Dynamic, INT, ImmutableString};

pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_fn("outcome_rows", outcome_rows)
        .register_fn("recent_rows", recent_rows)
        .register_fn("bucket_rows", bucket_rows)
        .register_fn("set_rows", set_rows)
        .register_fn("by_key_rows", by_key_rows);
}

fn text(key: &str) -> Dynamic {
    Dynamic::from(ImmutableString::from(key))
}

/// Rows sorted by the number at `at` (descending), then the text at `by`.
fn newest_first(mut rows: Vec<Array>, at: usize, by: usize) -> Array {
    let time = |row: &Array| row.get(at).map_or(f64::NEG_INFINITY, loose::num);
    let key = |row: &Array| row[by].clone().into_immutable_string().unwrap_or_default();
    rows.sort_by(|x, y| {
        let order: Ordering = time(x)
            .total_cmp(&time(y))
            .then_with(|| key(x).cmp(&key(y)));
        order.reverse()
    });
    rows.into_iter().map(Dynamic::from_array).collect()
}

/// Every key with its entry as a list.
fn keyed(field: &Dynamic) -> Vec<(String, Array)> {
    let Some(map) = crate::table::as_map(field) else {
        return Vec::new();
    };
    map.into_iter()
        .filter_map(|(k, e)| crate::table::as_array(&e).map(|e| (k.to_string(), e)))
        .collect()
}

pub fn outcome_rows(field: Dynamic) -> Array {
    let mut rows = Vec::new();
    for (key, cells) in keyed(&field) {
        let mut row = Array::with_capacity(cells.len() + 1);
        row.push(text(&key));
        for cell in cells {
            match crate::table::as_array(&cell) {
                // The attributes: each `[t, value]` gives its value, a never-seen one `()`.
                Some(attributes) => row.extend(attributes.iter().map(|a| {
                    crate::table::as_array(a)
                        .and_then(|pair| pair.get(1).cloned())
                        .unwrap_or(Dynamic::UNIT)
                })),
                None => row.push(cell),
            }
        }
        rows.push(row);
    }
    newest_first(rows, 2, 0)
}

/// Kept in the field's own order (newest first, capped), tombstones left
/// out; a column missing in a payload is `()`.
pub fn recent_rows(field: Dynamic, columns: Array) -> Array {
    let Some(entries) = crate::table::as_array(&field) else {
        return Array::new();
    };
    let names: Vec<String> = columns.iter().map(ToString::to_string).collect();
    let mut rows = Array::with_capacity(entries.len());
    for entry in entries {
        let Some(parts) = crate::table::as_array(&entry).filter(|p| p.len() >= 3) else {
            continue;
        };
        let payload = crate::table::as_map(&parts[2]).unwrap_or_default();
        // A tombstone of `byId`: removed, no fields left.
        if parts.len() == 5 && payload.is_empty() {
            continue;
        }
        let mut row = Array::with_capacity(2 + names.len());
        row.extend([parts[0].clone(), parts[1].clone()]);
        row.extend(
            names
                .iter()
                .map(|n| payload.get(n.as_str()).cloned().unwrap_or(Dynamic::UNIT)),
        );
        rows.push(Dynamic::from_array(row));
    }
    rows
}

/// The newest bucket first, within a bucket the larger key first. With
/// `rowOrder: created` an entry ends in `[created]`: within a bucket the row
/// created last comes first (one without a creation time after those), and
/// the creation time is not a column.
pub fn bucket_rows(field: Dynamic) -> Array {
    let Some(buckets) = crate::table::as_map(&field) else {
        return Array::new();
    };
    let mut rows = Vec::new();
    for (start, keys) in buckets {
        let Ok(start) = start.parse::<INT>() else {
            continue;
        };
        for (key, mut cells) in keyed(&keys) {
            let created = match cells.last().and_then(crate::table::as_array) {
                Some(first) => {
                    cells.pop();
                    first.first().and_then(|t| t.as_int().ok())
                }
                None => None,
            };
            let mut row = Array::with_capacity(cells.len() + 2);
            row.extend([Dynamic::from(start), text(&key)]);
            row.extend(cells);
            rows.push((start, created, key, row));
        }
    }
    rows.sort_by(|x, y| (y.0, y.1, &y.2).cmp(&(x.0, x.1, &x.2)));
    rows.into_iter()
        .map(|(.., row)| Dynamic::from_array(row))
        .collect()
}

/// Stored (`[t, present, payload]`, removed keys left out) or read (`[t, payload]`).
fn set_rows(field: Dynamic) -> Array {
    let mut rows = Vec::new();
    for (key, entry) in keyed(&field) {
        let (t, payload) = match entry.as_slice() {
            [t, present, payload] if present.as_bool() == Ok(true) => (t, payload),
            [t, payload] => (t, payload),
            _ => continue,
        };
        rows.push(vec![text(&key), t.clone(), payload.clone()]);
    }
    newest_first(rows, 1, 0)
}

fn by_key_rows(field: Dynamic) -> Array {
    let mut rows = Vec::new();
    for (key, entry) in keyed(&field) {
        if let [t, value] = entry.as_slice() {
            rows.push(vec![text(&key), t.clone(), value.clone()]);
        }
    }
    newest_first(rows, 1, 0)
}
