//! Values per key: the first value (`earliestByKey`) and a set with add and
//! remove, the later time winning (`keyedSet`). `keyedSet` times are whole
//! numbers (a fraction is cut), so a removal compares exactly.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use super::scalar::object;
use crate::py;

/// `{key: [t, value]}`: the earlier `t` wins; on equal times the smaller `repr(value)`.
pub(super) fn earliest_by_key(a: &Value, b: &Value) -> Result<Value, String> {
    let mut out = object(a)?.clone();
    for (key, v) in object(b)? {
        let merged = match out.get(key) {
            Some(old) if !old.is_null() && !v.is_null() => {
                let order =
                    py::cmp(&v[0], &old[0]).then_with(|| py::repr(&v[1]).cmp(&py::repr(&old[1])));
                if order == Ordering::Less {
                    v.clone()
                } else {
                    old.clone()
                }
            }
            Some(old) if v.is_null() => old.clone(),
            _ => v.clone(),
        };
        out.insert(key.clone(), merged);
    }
    Ok(Value::Object(out))
}

/// `{key: [t, present, payload]}`, stored or as a list of events
/// `{key, t, op: "add" | "remove", payload}`; the `n` keys changed most recently.
pub(super) fn keyed_set(a: &Value, b: &Value, n: usize) -> Result<Value, String> {
    let mut out = members(a)?;
    for (key, entry) in members(b)? {
        put(&mut out, key, entry);
    }
    Ok(Value::Object(super::outcomes::newest_by(out, n, 0)))
}

/// Present keys only, `{key: [t, payload]}`: `key in field` asks membership.
pub(super) fn read_keyed_set(value: &Value) -> Value {
    let Some(map) = value.as_object() else {
        return value.clone();
    };
    let present = map
        .iter()
        .filter(|(_, e)| e[1] == Value::Bool(true))
        .map(|(k, e)| (k.clone(), Value::Array(vec![e[0].clone(), e[2].clone()])));
    Value::Object(present.collect())
}

/// Which entry wins: the later time; on equal times a removal; then the larger `repr(payload)`.
fn later(x: &Value, y: &Value) -> Ordering {
    py::cmp(&x[0], &y[0])
        .then_with(|| y[1].as_bool().cmp(&x[1].as_bool()))
        .then_with(|| py::repr(&x[2]).cmp(&py::repr(&y[2])))
}

fn put(out: &mut Map<String, Value>, key: String, entry: Value) {
    if out
        .get(&key)
        .is_none_or(|old| later(old, &entry) != Ordering::Greater)
    {
        out.insert(key, entry);
    }
}

fn members(value: &Value) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, e) in map {
                let t = e.get(0).and_then(py::time);
                let entry = match (t, e.as_array()) {
                    (Some(t), Some(e)) if e.len() == 3 && e[1].is_boolean() => {
                        Value::Array(vec![t, e[1].clone(), e[2].clone()])
                    }
                    _ => {
                        return Err(format!(
                            "key '{key}': expected [t, present, payload], got {e}"
                        ));
                    }
                };
                out.insert(key.clone(), entry);
            }
            Ok(out)
        }
        Value::Array(events) => {
            let mut out = Map::new();
            for event in events {
                let (key, entry) = from_event(event)?;
                put(&mut out, key, entry);
            }
            Ok(out)
        }
        other => Err(format!(
            "expected an object or a list of events, got {other}"
        )),
    }
}

fn from_event(event: &Value) -> Result<(String, Value), String> {
    let (key, t) = super::outcomes::event_key(event)?;
    let t = py::time(&t).ok_or_else(|| format!("t must be a whole number, got {t}"))?;
    let present = match event["op"].as_str() {
        None | Some("add") => true,
        Some("remove") => false,
        Some(other) => return Err(format!("op must be add or remove, got '{other}'")),
    };
    let entry = vec![t, Value::Bool(present), event["payload"].clone()];
    Ok((key, Value::Array(entry)))
}
