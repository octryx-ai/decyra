//! `recent` with `byId`: one record per id, `[t, id, payload, times]`, where
//! `payload` is `{field: value}` and `times` says per field when it was set.
//! A contribution may leave out `times` (`[t, id, payload]`): every field
//! then has the contribution's `t`. A record's `t` is the earliest `t` of
//! its parts, so later events fill fields without moving the record.
//!
//! A removal `{t, id, op: "remove"}` drops every field set at or before
//! its time and is kept as a fifth element, `[t, id, payload, times,
//! removed]`, so that a late older event does not bring the record back.
//! What only fields set after the removal keep is the record again, its
//! `t` then the earliest of those fields; without them it is a tombstone
//! `[removed, id, {}, {}, removed]`, which no view shows and the cap `n`
//! does not count. Times are whole numbers: a fraction is cut (`py::time`).

use std::cmp::Ordering;
use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::scalar::array;
use crate::py;

struct Record {
    t: Value,
    id: Value,
    payload: Map<String, Value>,
    times: Map<String, Value>,
    /// The latest removal of this id.
    removed: Option<Value>,
}

impl Record {
    fn tombstone(&self) -> bool {
        self.removed.is_some() && self.payload.is_empty()
    }
}

pub(super) fn recent_by_id(a: &Value, b: &Value, n: usize) -> Result<Value, String> {
    let mut records: Vec<Record> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for entry in array(a)?.iter().chain(array(b)?) {
        let record = record(entry)?;
        if let Some(&at) = index.get(&py::repr(&record.id)) {
            fill(&mut records[at], record);
        } else {
            index.insert(py::repr(&record.id), records.len());
            records.push(record);
        }
    }
    records.iter_mut().for_each(settle);
    let (mut kept, mut tombstones): (Vec<Record>, Vec<Record>) =
        records.into_iter().partition(|r| !r.tombstone());
    kept.sort_by(|x, y| newer(x, y).reverse());
    kept.truncate(n);
    tombstones.sort_by(|x, y| newer(x, y).reverse());
    // A full list cuts every record older than its oldest anyway.
    if let Some(oldest) = kept.last().filter(|_| kept.len() == n) {
        tombstones.retain(|r| py::cmp(&r.t, &oldest.t) != Ordering::Less);
    }
    tombstones.truncate(n);
    Ok(Value::Array(
        kept.iter().chain(&tombstones).map(stored).collect(),
    ))
}

/// The records without field times and without tombstones, for `view: read`.
pub(super) fn read_recent_by_id(value: &Value) -> Value {
    let Some(entries) = value.as_array() else {
        return value.clone();
    };
    let plain = entries
        .iter()
        .filter(|e| !is_tombstone(e))
        .map(|e| match e.as_array() {
            Some(parts) => Value::Array(parts.iter().take(3).cloned().collect()),
            None => e.clone(),
        });
    Value::Array(plain.collect())
}

/// A stored tombstone: a removal mark and no field.
fn is_tombstone(entry: &Value) -> bool {
    entry
        .as_array()
        .is_some_and(|parts| parts.len() == 5 && parts[2].as_object().is_some_and(Map::is_empty))
}

fn record(entry: &Value) -> Result<Record, String> {
    if entry.is_object() {
        return removal(entry);
    }
    let parts = array(entry)?;
    let bad = || format!("expected [t, id, {{fields}}(, {{times}}(, removed))], got {entry}");
    if !(3..=5).contains(&parts.len()) || parts[1].is_null() {
        return Err(bad());
    }
    let t = py::time(&parts[0]).ok_or_else(bad)?;
    let payload = match &parts[2] {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        _ => return Err(bad()),
    };
    let times = match parts.get(3) {
        None => payload.keys().map(|k| (k.clone(), t.clone())).collect(),
        Some(Value::Object(times)) => (payload.keys())
            .map(|k| Some((k.clone(), times.get(k).and_then(py::time)?)))
            .collect::<Option<Map<String, Value>>>()
            .ok_or_else(bad)?,
        Some(_) => return Err(bad()),
    };
    let removed = match parts.get(4) {
        None => None,
        Some(removed) => Some(py::time(removed).ok_or_else(bad)?),
    };
    Ok(Record {
        t,
        id: parts[1].clone(),
        payload,
        times,
        removed,
    })
}

/// `{t, id, op: "remove"}`: removes what was set until `t`.
fn removal(entry: &Value) -> Result<Record, String> {
    let (t, id) = (py::time(&entry["t"]), &entry["id"]);
    let Some(t) = t.filter(|_| entry["op"] == "remove" && !id.is_null()) else {
        return Err(format!(
            "expected {{t, id, op: \"remove\"}} or [t, id, {{fields}}], got {entry}"
        ));
    };
    Ok(Record {
        t: t.clone(),
        id: id.clone(),
        payload: Map::new(),
        times: Map::new(),
        removed: Some(t.clone()),
    })
}

/// Per field the later time wins; on equal times the larger `repr(value)`.
/// The later removal is kept.
fn fill(into: &mut Record, from: Record) {
    into.t = py::min(&into.t, &from.t).clone();
    into.removed = match (into.removed.take(), from.removed) {
        (Some(x), Some(y)) => Some(py::max(&x, &y).clone()),
        (x, y) => x.or(y),
    };
    for (field, value) in from.payload {
        let t = from.times.get(&field).cloned().unwrap_or(Value::Null);
        let wins = match (into.payload.get(&field), into.times.get(&field)) {
            (Some(old), Some(old_t)) => py::cmp(&t, old_t)
                .then_with(|| py::repr(&value).cmp(&py::repr(old)))
                .is_gt(),
            _ => true,
        };
        if wins {
            into.payload.insert(field.clone(), value);
            into.times.insert(field, t);
        }
    }
}

/// After a removal: fields set at or before it go (a removal wins a tie);
/// the record's time is the earliest field left, or the removal's.
fn settle(record: &mut Record) {
    let Some(removed) = record.removed.clone() else {
        return;
    };
    let gone: Vec<String> = (record.times.iter())
        .filter(|(_, t)| py::cmp(t, &removed) != Ordering::Greater)
        .map(|(field, _)| field.clone())
        .collect();
    for field in gone {
        record.payload.remove(&field);
        record.times.remove(&field);
    }
    let earliest = record.times.values().min_by(|x, y| py::cmp(x, y));
    record.t = earliest.unwrap_or(&removed).clone();
}

/// Later `t` first; on equal times the larger id (`repr` when the ids do not compare).
fn newer(x: &Record, y: &Record) -> Ordering {
    py::cmp(&x.t, &y.t)
        .then_with(|| py::cmp(&x.id, &y.id))
        .then_with(|| py::repr(&x.id).cmp(&py::repr(&y.id)))
}

fn stored(r: &Record) -> Value {
    match &r.removed {
        Some(removed) => json!([r.t, r.id, r.payload, r.times, removed]),
        None => json!([r.t, r.id, r.payload, r.times]),
    }
}
