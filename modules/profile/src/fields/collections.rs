//! Bounded collections: top-k, stats per key, distinct, recent, open entries.

use std::cmp::Ordering;

use serde_json::{Map, Value, json};

use super::scalar::{array, object, read_stats, stats};
use crate::{hll, py};

/// Removes and returns the entry with the smallest `rank`; ties keep the first.
fn pop_min<F: Fn(&str, &Value) -> Vec<Value>>(
    items: &mut Map<String, Value>,
    rank: F,
) -> Option<Value> {
    let mut smallest: Option<(String, Vec<Value>)> = None;
    for (key, value) in items.iter() {
        let r = rank(key, value);
        if smallest.as_ref().is_none_or(|(_, best)| {
            py::cmp(&Value::Array(r.clone()), &Value::Array(best.clone())) == Ordering::Less
        }) {
            smallest = Some((key.clone(), r));
        }
    }
    smallest.and_then(|(key, _)| items.remove(&key))
}

pub(super) fn top_k(a: &Value, b: &Value, k: usize) -> Result<Value, String> {
    let mut items = object(&a["items"])?.clone();
    for (v, entry) in object(&b["items"])? {
        let merged = match items.get(v) {
            Some(old) => json!([py::add(&old[0], &entry[0]), py::max(&old[1], &entry[1])]),
            None => json!([entry[0], entry[1]]),
        };
        items.insert(v.clone(), merged);
    }
    let mut others = py::add(&a["others"], &b["others"]);
    while items.len() > k {
        let rank = |v: &str, e: &Value| vec![e[0].clone(), e[1].clone(), Value::from(v)];
        if let Some(entry) = pop_min(&mut items, rank) {
            others = py::add(&others, &entry[0]);
        }
    }
    Ok(json!({"items": items, "others": others}))
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn read_top_k(value: &Value) -> Value {
    let items = value["items"].as_object().cloned().unwrap_or_default();
    let total = items
        .values()
        .fold(value["others"].clone(), |acc, e| py::add(&acc, &e[0]));
    let t = total.as_f64().unwrap_or(0.0);
    let shares: Map<String, Value> = if t == 0.0 {
        Map::new()
    } else {
        items
            .iter()
            .map(|(v, e)| (v.clone(), py::float(e[0].as_f64().unwrap_or(0.0) / t)))
            .collect()
    };
    json!({"total": total, "shares": shares, "others": value["others"]})
}

pub(super) fn stats_by_key(a: &Value, b: &Value, k: usize) -> Result<Value, String> {
    let mut items = object(&a["items"])?.clone();
    for (key, v) in object(&b["items"])? {
        let merged = match items.get(key) {
            Some(old) => stats(old, v)?,
            None => v.clone(),
        };
        items.insert(key.clone(), merged);
    }
    let mut others = stats(&a["others"], &b["others"])?;
    while items.len() > k {
        if let Some(entry) = pop_min(&mut items, |key, e| vec![e[0].clone(), Value::from(key)]) {
            others = stats(&others, &entry)?;
        }
    }
    Ok(json!({"items": items, "others": others}))
}

pub(super) fn read_stats_by_key(value: &Value) -> Value {
    let items = value["items"].as_object().cloned().unwrap_or_default();
    Value::Object(
        items
            .iter()
            .map(|(k, v)| (k.clone(), read_stats(v, 1000)))
            .collect(),
    )
}

fn member(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("distinct members must be strings, got {value}"))
}

pub(super) fn distinct(a: &Value, b: &Value, limit: usize) -> Result<Value, String> {
    if a["sketch"].is_null() && b["sketch"].is_null() {
        let mut members: Vec<&str> = array(&a["members"])?
            .iter()
            .chain(array(&b["members"])?)
            .map(member)
            .collect::<Result<_, _>>()?;
        members.sort_unstable();
        members.dedup();
        if members.len() <= limit {
            return Ok(json!({"members": members, "sketch": null}));
        }
        let mut registers = hll::empty();
        for m in &members {
            hll::add(&mut registers, m);
        }
        return Ok(json!({"members": [], "sketch": hll::to_text(&registers)}));
    }
    let mut registers = hll::empty();
    for value in [a, b] {
        if let Some(sketch) = value["sketch"].as_str() {
            hll::merge(&mut registers, &hll::from_text(sketch)?);
        }
        for m in array(&value["members"])? {
            hll::add(&mut registers, member(m)?);
        }
    }
    Ok(json!({"members": [], "sketch": hll::to_text(&registers)}))
}

pub(super) fn read_distinct(value: &Value) -> Result<Value, String> {
    match value["sketch"].as_str() {
        None => Ok(Value::from(array(&value["members"])?.len())),
        Some(sketch) => Ok(Value::from(hll::estimate(&hll::from_text(sketch)?))),
    }
}

/// `[t, id, payload]` entries; b replaces a for the same (t, id); newest n.
pub(super) fn recent(a: &Value, b: &Value, n: usize) -> Result<Value, String> {
    let mut entries: Vec<Value> = Vec::new();
    for e in array(a)?.iter().chain(array(b)?) {
        if !e.is_array() {
            return Err(format!(
                "expected [t, id, payload] (a removal needs byId), got {e}"
            ));
        }
        let same = |x: &Value| {
            py::cmp(&x[0], &e[0]) == Ordering::Equal && py::cmp(&x[1], &e[1]) == Ordering::Equal
        };
        match entries.iter_mut().find(|x| same(x)) {
            Some(slot) => *slot = e.clone(),
            None => entries.push(e.clone()),
        }
    }
    entries.sort_by(|x, y| {
        py::cmp(&x[0], &y[0])
            .then_with(|| py::cmp(&x[1], &y[1]))
            .reverse()
    });
    entries.truncate(n);
    Ok(Value::Array(entries))
}

/// `{open: {id: [t, payload]}, closed: {id: t}}`; limits are (keep, closed keep, closed n).
pub(super) fn open_entries(
    a: &Value,
    b: &Value,
    n: usize,
    limits: (i64, i64, usize),
) -> Result<Value, String> {
    let (keep, closed_keep, closed_n) = limits;
    let mut closed = object(&a["closed"])?.clone();
    for (id, t) in object(&b["closed"])? {
        let merged = py::max(closed.get(id).unwrap_or(t), t).clone();
        closed.insert(id.clone(), merged);
    }
    let mut opened = object(&a["open"])?.clone();
    opened.extend(object(&b["open"])?.clone());
    opened.retain(|id, _| !closed.contains_key(id));
    let times = opened.values().map(|e| &e[0]).chain(closed.values());
    if let Some(newest) = times.max_by(|x, y| py::cmp(x, y)).and_then(Value::as_f64) {
        #[allow(clippy::cast_precision_loss)]
        let since =
            |t: &Value, window: i64| t.as_f64().unwrap_or(f64::MIN) >= newest - window as f64;
        opened.retain(|_, e| since(&e[0], keep));
        closed.retain(|_, t| since(t, closed_keep));
    }
    Ok(json!({"open": newest_n(opened, n, |e| &e[0]), "closed": newest_n(closed, closed_n, |t| t)}))
}

/// The n entries with the largest (time, id).
fn newest_n(map: Map<String, Value>, n: usize, time: fn(&Value) -> &Value) -> Map<String, Value> {
    if map.len() <= n {
        return map;
    }
    let mut entries: Vec<(String, Value)> = map.into_iter().collect();
    entries.sort_by(|x, y| {
        py::cmp(time(&x.1), time(&y.1))
            .then_with(|| x.0.cmp(&y.0))
            .reverse()
    });
    entries.truncate(n);
    entries.into_iter().collect()
}
