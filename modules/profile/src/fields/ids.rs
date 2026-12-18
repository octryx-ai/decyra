//! `eventIds`: the ids of the contributions `profile_update` applied to a
//! profile, `{id: t}` with the contribution's time, so that a redelivered
//! event is skipped. Kept are the ids within `keepSeconds` of the newest
//! and of those the `n` newest (on equal times the larger id).

use std::cmp::Ordering;

use serde_json::{Map, Value};

use super::scalar::object;
use crate::py;

pub(super) fn event_ids(
    a: &Value,
    b: &Value,
    n: Option<usize>,
    keep_seconds: Option<i64>,
) -> Result<Value, String> {
    let mut out = ids(a)?;
    for (id, t) in ids(b)? {
        let later = out.get(&id).map_or(&t, |old| py::max(old, &t)).clone();
        out.insert(id, later);
    }
    let newest = out.values().filter_map(Value::as_f64).reduce(f64::max);
    if let (Some(newest), Some(keep)) = (newest, keep_seconds) {
        #[allow(clippy::cast_precision_loss)]
        let oldest = newest - keep as f64;
        out.retain(|_, t| t.as_f64().is_some_and(|t| t >= oldest));
    }
    if let Some(n) = n.filter(|n| out.len() > *n) {
        let mut entries: Vec<(String, Value)> = out.into_iter().collect();
        let recency = |x: &(String, Value), y: &(String, Value)| -> Ordering {
            py::cmp(&x.1, &y.1).then_with(|| x.0.cmp(&y.0))
        };
        entries.sort_by(|x, y| recency(x, y).reverse());
        entries.truncate(n);
        out = entries.into_iter().collect();
    }
    Ok(Value::Object(out))
}

/// `{id: t}` with whole-number times (a fraction is cut).
fn ids(value: &Value) -> Result<Map<String, Value>, String> {
    let time = |(id, t): (&String, &Value)| match py::time(t) {
        Some(t) => Ok((id.clone(), t)),
        None => Err(format!("id '{id}': expected a number time, got {t}")),
    };
    object(value)?.iter().map(time).collect()
}
