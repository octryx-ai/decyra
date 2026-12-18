//! Counts, windows, last values and number statistics.

use std::cmp::Ordering;

use serde_json::{Map, Value, json};

use crate::py;

pub(super) fn object(value: &Value) -> Result<&Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("expected an object, got {value}"))
}

pub(super) fn array(value: &Value) -> Result<&Vec<Value>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("expected a list, got {value}"))
}

/// Adds b's counts into a copy of a.
pub(super) fn counts(a: &Value, b: &Value) -> Result<Value, String> {
    Ok(Value::Object(add_counts(object(a)?, object(b)?)))
}

fn add_counts(a: &Map<String, Value>, b: &Map<String, Value>) -> Map<String, Value> {
    let mut out = a.clone();
    for (key, n) in b {
        let sum = out
            .get(key)
            .map_or_else(|| n.clone(), |old| py::add(old, n));
        out.insert(key.clone(), sum);
    }
    out
}

/// Bucket counts; buckets older than `keep` buckets before the newest are cut.
pub(super) fn window(a: &Value, b: &Value, bucket: i64, keep: i64) -> Result<Value, String> {
    let out = add_counts(object(a)?, object(b)?);
    let start = |key: &str| {
        key.parse::<i64>()
            .map_err(|_| format!("bucket '{key}' is not a number"))
    };
    let Some(newest) = out
        .keys()
        .map(|k| start(k))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
    else {
        return Ok(Value::Object(out));
    };
    let oldest_kept = newest - (keep - 1) * bucket;
    let mut kept = Map::new();
    for (key, n) in out {
        if start(&key)? >= oldest_kept {
            kept.insert(key, n);
        }
    }
    Ok(Value::Object(kept))
}

/// `[t, value]`: later t wins; on equal t the larger `repr(value)`.
pub(super) fn last(a: &Value, b: &Value) -> Value {
    if a.is_null() || b.is_null() {
        return if a.is_null() { b.clone() } else { a.clone() };
    }
    let order = py::cmp(&b[0], &a[0]).then_with(|| py::repr(&b[1]).cmp(&py::repr(&a[1])));
    if order == Ordering::Greater {
        b.clone()
    } else {
        a.clone()
    }
}

pub(super) fn last_by_key(a: &Value, b: &Value) -> Result<Value, String> {
    let mut out = object(a)?.clone();
    for (key, v) in object(b)? {
        let merged = last(out.get(key).unwrap_or(&Value::Null), v);
        out.insert(key.clone(), merged);
    }
    Ok(Value::Object(out))
}

pub(super) fn read_last_by_key(value: &Value) -> Value {
    let Some(map) = value.as_object() else {
        return Value::Null;
    };
    Value::Object(
        map.iter()
            .map(|(k, v)| (k.clone(), v.get(1).cloned().unwrap_or(Value::Null)))
            .collect(),
    )
}

pub(super) fn stats_empty() -> Value {
    json!([0, 0, 0, null])
}

/// `[count, sum, squares, max]` element-wise.
pub(super) fn stats(a: &Value, b: &Value) -> Result<Value, String> {
    let (a, b) = (array(a)?, array(b)?);
    if a.len() != 4 || b.len() != 4 {
        return Err("stats need four elements".into());
    }
    Ok(json!([
        py::add(&a[0], &b[0]),
        py::add(&a[1], &b[1]),
        py::add(&a[2], &b[2]),
        py::high(&a[3], &b[3])
    ]))
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn read_stats(value: &Value, scale: i64) -> Value {
    let n = value[0].as_f64().unwrap_or(0.0);
    if n == 0.0 {
        return json!({"count": 0, "mean": null, "std": null, "max": null});
    }
    let (total, squares, scale) = (
        value[1].as_f64().unwrap_or(0.0),
        value[2].as_f64().unwrap_or(0.0),
        scale as f64,
    );
    let mean = total / n;
    let variance = (squares / n - mean * mean).max(0.0);
    // `** 0.5` as in the reference: pow, not sqrt. Optimised builds turn a
    // constant 0.5 into sqrt, which differs in the last bit.
    let std = variance.powf(std::hint::black_box(0.5));
    let top = value[3]
        .as_f64()
        .map_or(Value::Null, |t| py::float(t / scale));
    json!({"count": value[0], "mean": py::float(mean / scale), "std": py::float(std / scale), "max": top})
}
