//! Counts per key and outcome: `{key: [first, last, count, then per outcome
//! of the field's list: first, last, count(, attributes)]}`, the `n` keys seen
//! most recently. With `attributes` the entry ends in one list with a
//! `[t, value]` (or `null`) per attribute: the last-seen value. A
//! contribution is either that form or a list of events
//! `{key, t, outcome, <attribute>: value}`; an outcome not in the list counts
//! only overall, an attribute missing or `null` leaves the stored value.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use super::scalar::last;
use crate::py;

/// One time slot of `[first, last, count]` per group: overall, then each outcome.
const SLOT: usize = 3;

/// Names an event uses itself; an attribute cannot take them.
const RESERVED: [&str; 3] = ["key", "t", "outcome"];

pub(super) struct Layout<'a> {
    pub outcomes: &'a [String],
    pub attributes: &'a [String],
}

impl Layout<'_> {
    fn counters(&self) -> usize {
        SLOT * (1 + self.outcomes.len())
    }
}

pub(super) fn outcomes_by_key(
    a: &Value,
    b: &Value,
    layout: &Layout,
    (n, max_age): (usize, Option<i64>),
) -> Result<Value, String> {
    let mut out = entries(a, layout)?;
    for (key, entry) in entries(b, layout)? {
        put(&mut out, key, entry);
    }
    if let Some(max_age) = max_age {
        // Keys last seen longer than `maxAgeSeconds` before the newest go.
        let newest = out.values().filter_map(|e| e[1].as_f64()).reduce(f64::max);
        #[allow(clippy::cast_precision_loss)]
        let oldest = newest.map(|t| t - max_age as f64);
        out.retain(|_, e| oldest.is_none_or(|o| e[1].as_f64().is_some_and(|t| t >= o)));
    }
    Ok(Value::Object(newest_by(out, n, 1)))
}

/// Duplicate or empty names would make the layout ambiguous.
pub(super) fn check(outcomes: &[String], attributes: &[String]) -> Result<(), String> {
    unique("outcomes", outcomes)?;
    unique("attributes", attributes)?;
    match attributes.iter().find(|a| RESERVED.contains(&a.as_str())) {
        Some(name) => Err(format!(
            "attributes: '{name}' is a name of the event itself"
        )),
        None => Ok(()),
    }
}

pub(super) fn unique(what: &str, names: &[String]) -> Result<(), String> {
    for (i, name) in names.iter().enumerate() {
        if name.is_empty() || names[..i].contains(name) {
            return Err(format!("{what}: '{name}' is empty or named twice"));
        }
    }
    Ok(())
}

/// An event's key (a number becomes its text) and its number `t`.
pub(super) fn event_key(event: &Value) -> Result<(String, Value), String> {
    let key = match &event["key"] {
        Value::String(key) => key.clone(),
        Value::Number(key) => key.to_string(),
        _ => return Err(format!("an event needs a text or number key, got {event}")),
    };
    let t = &event["t"];
    if !t.is_number() {
        return Err(format!("an event needs a number t, got {event}"));
    }
    Ok((key, t.clone()))
}

fn put(out: &mut Map<String, Value>, key: String, entry: Value) {
    let merged = match out.get(&key) {
        Some(old) => merge_entry(old, &entry),
        None => entry,
    };
    out.insert(key, merged);
}

/// Either side as `{key: entry}`, every entry checked against the layout.
fn entries(value: &Value, layout: &Layout) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => {
            for (key, entry) in map {
                checked(key, entry, layout)?;
            }
            Ok(map.clone())
        }
        Value::Array(events) => {
            let mut out = Map::new();
            for event in events {
                let (key, entry) = from_event(event, layout)?;
                put(&mut out, key, entry);
            }
            Ok(out)
        }
        other => Err(format!(
            "expected an object or a list of events, got {other}"
        )),
    }
}

fn checked(key: &str, entry: &Value, layout: &Layout) -> Result<(), String> {
    let width = layout.counters();
    let attributes = layout.attributes.len();
    let pair = |v: &Value| {
        v.is_null()
            || v.as_array()
                .is_some_and(|p| p.len() == 2 && p[0].is_number())
    };
    let ok = entry.as_array().is_some_and(|e| {
        let counters = e.iter().take(width).all(|v| v.is_number() || v.is_null());
        let tail = match &e[width.min(e.len())..] {
            [] => attributes == 0,
            [Value::Array(list)] => {
                attributes > 0 && list.len() == attributes && list.iter().all(pair)
            }
            _ => false,
        };
        e.len() >= width && counters && tail
    });
    if ok {
        Ok(())
    } else {
        let tail = if attributes == 0 {
            String::new()
        } else {
            format!(" and a list of {attributes} [t, value] or nulls")
        };
        Err(format!(
            "key '{key}': expected {width} numbers or nulls{tail}, got {entry}"
        ))
    }
}

/// One event as one entry: seen once at `t`, overall and for its outcome.
fn from_event(event: &Value, layout: &Layout) -> Result<(String, Value), String> {
    let (key, t) = event_key(event)?;
    let seen = [t.clone(), t.clone(), Value::from(1)];
    let unseen = [Value::Null, Value::Null, Value::from(0)];
    let outcome = event["outcome"].as_str();
    let mut entry = seen.to_vec();
    for name in layout.outcomes {
        let slot = if outcome == Some(name.as_str()) {
            &seen
        } else {
            &unseen
        };
        entry.extend_from_slice(slot);
    }
    if !layout.attributes.is_empty() {
        let attribute = |name: &String| match &event[name.as_str()] {
            Value::Null => Value::Null,
            value => Value::Array(vec![t.clone(), value.clone()]),
        };
        entry.push(Value::Array(
            layout.attributes.iter().map(attribute).collect(),
        ));
    }
    Ok((key, Value::Array(entry)))
}

/// Earlier first, later last, counts added, slot by slot; per attribute the
/// later `[t, value]` (on equal times the larger `repr(value)`).
fn merge_entry(a: &Value, b: &Value) -> Value {
    let (a, b) = (a.as_array(), b.as_array());
    let (a, b) = (
        a.map_or(&[][..], Vec::as_slice),
        b.map_or(&[][..], Vec::as_slice),
    );
    let merged = a.iter().zip(b).enumerate().map(|(i, pair)| match pair {
        (Value::Array(x), Value::Array(y)) => {
            Value::Array(x.iter().zip(y).map(|(p, q)| last(p, q)).collect())
        }
        (x, y) => match i % SLOT {
            0 => py::low(x, y),
            1 => py::high(x, y),
            _ => py::add(x, y),
        },
    });
    Value::Array(merged.collect())
}

/// The `n` entries with the latest time at `at`; on equal times the larger key.
pub(super) fn newest_by(map: Map<String, Value>, n: usize, at: usize) -> Map<String, Value> {
    if map.len() <= n {
        return map;
    }
    let mut entries: Vec<(String, Value)> = map.into_iter().collect();
    let recency = |x: &(String, Value), y: &(String, Value)| -> Ordering {
        py::cmp(&x.1[at], &y.1[at]).then_with(|| x.0.cmp(&y.0))
    };
    entries.sort_by(|x, y| recency(x, y).reverse());
    entries.truncate(n);
    entries.into_iter().collect()
}
