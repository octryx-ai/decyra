//! Count and named sums per time bucket and key, overall and per outcome:
//! `{bucket_start: {key: [n, sums…, then per outcome of the list: n, sums…]}}`.
//! A contribution is that form or a list of events
//! `{key, t, outcome, n, <sum>: number}`; a missing sum adds 0, a missing
//! `n` counts 1 (`n: 0` adds sums without counting an event). Buckets older
//! than `keep` buckets before the newest are cut, as in `window`; with
//! `maxRows` at most that many bucket × key rows stay, the newest buckets
//! first and within a bucket the larger key.
//!
//! With `rowOrder: created` an entry ends in `[created]`, the contribution
//! time of the first contribution to its bucket and key: the earlier one
//! wins, so it never moves on later contributions and does not depend on the
//! arrival order. An entry stored without it stays without (created before
//! every known time) and orders as with `rowOrder: key`.

use serde_json::{Map, Value};

use super::RowOrder;
use super::outcomes::{event_key, unique};
use super::scalar::object;
use crate::py;

pub(super) struct Layout<'a> {
    bucket: i64,
    sums: &'a [String],
    outcomes: &'a [String],
    created: bool,
}

impl<'a> Layout<'a> {
    pub(super) fn new(
        bucket: i64,
        sums: &'a [String],
        outcomes: &'a [String],
        order: RowOrder,
    ) -> Self {
        Self {
            bucket,
            sums,
            outcomes,
            created: order == RowOrder::Created,
        }
    }

    /// Count and sums of one group.
    fn group(&self) -> usize {
        1 + self.sums.len()
    }

    fn width(&self) -> usize {
        self.group() * (1 + self.outcomes.len())
    }
}

pub(super) fn check(
    bucket: i64,
    keep: i64,
    sums: &[String],
    outcomes: &[String],
) -> Result<(), String> {
    if bucket <= 0 || keep <= 0 {
        return Err("bucketSeconds and keep must be positive".into());
    }
    unique("sums", sums)?;
    unique("outcomes", outcomes)?;
    match sums
        .iter()
        .find(|s| ["key", "t", "outcome", "n"].contains(&s.as_str()))
    {
        Some(name) => Err(format!("sums: '{name}' is a name of the event itself")),
        None => Ok(()),
    }
}

pub(super) fn buckets_by_key(
    a: &Value,
    b: &Value,
    layout: &Layout,
    (keep, max_rows): (i64, Option<usize>),
) -> Result<Value, String> {
    let width = layout.width();
    let mut out = buckets(a, layout)?;
    for (start, keys) in buckets(b, layout)? {
        add_bucket(&mut out, start, object(&keys)?, width);
    }
    if !layout.created {
        for keys in out.values_mut().filter_map(Value::as_object_mut) {
            for entry in keys.values_mut().filter_map(Value::as_array_mut) {
                entry.truncate(width);
            }
        }
    }
    let newest = out
        .keys()
        .map(|k| start_of(k))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max();
    if let Some(newest) = newest {
        let oldest_kept = newest - (keep - 1) * layout.bucket;
        out.retain(|k, _| start_of(k).is_ok_and(|s| s >= oldest_kept));
    }
    if let Some(max) = max_rows {
        cap_rows(&mut out, max, width);
    }
    Ok(Value::Object(out))
}

/// The first `max` rows in the order of `bucket_rows`: the newest bucket
/// first, within a bucket the row created last (one without a creation time
/// last), then the larger key; a bucket left without keys goes.
fn cap_rows(out: &mut Map<String, Value>, max: usize, width: usize) {
    let mut rows: Vec<(i64, Option<i64>, String, String)> = Vec::new();
    for (start, keys) in out.iter() {
        let at = start_of(start).unwrap_or(i64::MIN);
        let keys = keys.as_object().into_iter().flatten();
        rows.extend(keys.map(|(key, entry)| {
            let first = entry.as_array().and_then(|e| created(e, width));
            (at, first, key.clone(), start.clone())
        }));
    }
    if rows.len() <= max {
        return;
    }
    rows.sort_by(|x, y| (y.0, y.1, &y.2).cmp(&(x.0, x.1, &x.2)));
    for (_, _, key, start) in rows.drain(max..) {
        if let Some(Value::Object(keys)) = out.get_mut(&start) {
            keys.remove(&key);
        }
    }
    out.retain(|_, keys| keys.as_object().is_none_or(|k| !k.is_empty()));
}

fn start_of(key: &str) -> Result<i64, String> {
    key.parse::<i64>()
        .map_err(|_| format!("bucket '{key}' is not a number"))
}

/// The creation time an entry ends in, if it has one.
fn created(entry: &[Value], width: usize) -> Option<i64> {
    match entry.get(width)?.as_array()?.as_slice() {
        [t] => t.as_i64(),
        _ => None,
    }
}

/// Counts and sums add up; of two creation times the earlier stays, and
/// an entry without one makes the sum go without.
fn add_bucket(
    out: &mut Map<String, Value>,
    start: String,
    keys: &Map<String, Value>,
    width: usize,
) {
    let Value::Object(into) = out
        .entry(start)
        .or_insert_with(|| Value::Object(Map::new()))
    else {
        return;
    };
    for (key, entry) in keys {
        let sum = match into.get(key) {
            Some(Value::Array(old)) => {
                let cells = entry.as_array().map_or(&[][..], Vec::as_slice);
                let mut added: Vec<Value> = (old.iter().zip(cells).take(width))
                    .map(|(x, y)| py::add(x, y))
                    .collect();
                let first = created(old, width)
                    .zip(created(cells, width))
                    .map(|(x, y)| x.min(y));
                added.extend(first.map(|t| Value::from(vec![t])));
                Value::Array(added)
            }
            _ => entry.clone(),
        };
        into.insert(key.clone(), sum);
    }
}

/// Either side as `{start: {key: entry}}`, every entry checked against the layout.
fn buckets(value: &Value, layout: &Layout) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => {
            for (start, keys) in map {
                start_of(start)?;
                for (key, entry) in object(keys)? {
                    let width = layout.width();
                    let ok = entry.as_array().is_some_and(|e| {
                        let dated = e.len() == width + 1 && created(e, width).is_some();
                        (e.len() == width || dated) && e.iter().take(width).all(Value::is_number)
                    });
                    if !ok {
                        return Err(format!(
                            "bucket {start} key '{key}': expected {width} numbers \
                             (and [created]), got {entry}"
                        ));
                    }
                }
            }
            Ok(map.clone())
        }
        Value::Array(events) => {
            let mut out = Map::new();
            for event in events {
                let (start, key, entry) = from_event(event, layout)?;
                add_bucket(
                    &mut out,
                    start,
                    &Map::from_iter([(key, entry)]),
                    layout.width(),
                );
            }
            Ok(out)
        }
        other => Err(format!(
            "expected an object or a list of events, got {other}"
        )),
    }
}

/// One event: its bucket, its key, and its count `n` (default 1) with its
/// sums overall and for its outcome.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn from_event(event: &Value, layout: &Layout) -> Result<(String, String, Value), String> {
    let (key, t) = event_key(event)?;
    let start = match t.as_i64() {
        Some(t) => t.div_euclid(layout.bucket) * layout.bucket,
        None => (t.as_f64().unwrap_or(0.0) / layout.bucket as f64).floor() as i64 * layout.bucket,
    };
    let count = match &event["n"] {
        Value::Null => Value::from(1),
        n if n.as_f64().is_some_and(|n| n >= 0.0) => n.clone(),
        other => return Err(format!("n must be a number of at least 0, got {other}")),
    };
    let mut seen = vec![count];
    for name in layout.sums {
        match &event[name.as_str()] {
            Value::Null => seen.push(Value::from(0)),
            v if v.is_number() => seen.push(v.clone()),
            other => return Err(format!("sum '{name}' must be a number, got {other}")),
        }
    }
    let unseen = vec![Value::from(0); layout.group()];
    let outcome = event["outcome"].as_str();
    let mut entry = seen.clone();
    for name in layout.outcomes {
        entry.extend_from_slice(if outcome == Some(name.as_str()) {
            &seen
        } else {
            &unseen
        });
    }
    if layout.created {
        let t = py::time(&t).ok_or_else(|| format!("t must be a whole number, got {t}"))?;
        entry.push(Value::from(vec![t]));
    }
    Ok((start.to_string(), key, Value::Array(entry)))
}
