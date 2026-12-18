//! Partners of one entity in one field:
//! `{partner: [requests, first, last, passes, first_pass, last_pass(, stats)]}`.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use super::scalar::{object, stats, stats_empty};
use crate::py;

pub(super) fn links(a: &Value, b: &Value, n: usize, stats: bool) -> Result<Value, String> {
    let mut out = object(a)?.clone();
    for (key, entry) in object(b)? {
        let merged = match out.get(key) {
            Some(old) => merge_entry(old, entry, stats)?,
            None => entry.clone(),
        };
        out.insert(key.clone(), merged);
    }
    if out.len() > n {
        // Keeps the n partners seen most recently; the key breaks ties.
        let mut entries: Vec<(String, Value)> = out.into_iter().collect();
        entries.sort_by(|x, y| recency(&x.0, &x.1).cmp_with(&recency(&y.0, &y.1)).reverse());
        entries.truncate(n);
        out = entries.into_iter().collect::<Map<_, _>>();
    }
    Ok(Value::Object(out))
}

/// Last contact (request or pass), then the key.
struct Recency<'a> {
    time: Value,
    key: &'a str,
}

impl Recency<'_> {
    fn cmp_with(&self, other: &Self) -> Ordering {
        py::cmp(&self.time, &other.time).then_with(|| self.key.cmp(other.key))
    }
}

fn recency<'a>(key: &'a str, entry: &Value) -> Recency<'a> {
    let zero = Value::from(0);
    let mut time = &zero;
    for t in [&entry[2], &entry[5]] {
        if !t.is_null() {
            time = py::max(time, t);
        }
    }
    Recency {
        time: time.clone(),
        key,
    }
}

fn merge_entry(a: &Value, b: &Value, with_stats: bool) -> Result<Value, String> {
    let mut merged = vec![
        py::add(&a[0], &b[0]),
        py::low(&a[1], &b[1]),
        py::high(&a[2], &b[2]),
        py::add(&a[3], &b[3]),
        py::low(&a[4], &b[4]),
        py::high(&a[5], &b[5]),
    ];
    if with_stats {
        let side = |v: &Value| v.get(6).cloned().unwrap_or_else(stats_empty);
        merged.push(stats(&side(a), &side(b))?);
    }
    Ok(Value::Array(merged))
}
