//! Age limits and group caps applied after a merge (`limits.rs` parses
//! them): `recent` and `bucketsByKey` keep what lies at most `maxAge`
//! before their newest row or bucket, `bucketsByKey` the tighter `crowded`
//! age while it holds more rows, `outcomesByKey` the `n` newest keys per
//! group. Times are compared in the field's time unit.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::Field;
use super::outcomes::newest_by;
use crate::limits::{Limits, PerGroup};

impl Limits {
    /// `value` (a merged field of type `field`) within these limits.
    pub(crate) fn apply(&self, field: &Field, value: Value) -> Value {
        match (field, value) {
            (Field::Recent { .. }, Value::Array(rows)) if self.max_age.is_some() => {
                Value::Array(recent(rows, self.max_age.unwrap_or(i64::MAX)))
            }
            (Field::BucketsByKey { .. }, Value::Object(buckets)) => {
                Value::Object(self.buckets(buckets))
            }
            (Field::OutcomesByKey { .. }, Value::Object(keys)) => match &self.per_group {
                Some(group) => Value::Object(per_group(keys, group)),
                None => Value::Object(keys),
            },
            (_, value) => value,
        }
    }

    fn buckets(&self, mut buckets: Map<String, Value>) -> Map<String, Value> {
        if let Some(age) = self.max_age {
            older_buckets(&mut buckets, age);
        }
        if let Some((rows, age)) = self.crowded {
            let count: usize = buckets
                .values()
                .filter_map(Value::as_object)
                .map(Map::len)
                .sum();
            if count > rows {
                older_buckets(&mut buckets, age);
            }
        }
        buckets
    }
}

/// Rows `[t, …]` whose `t` lies at most `age` before the newest `t`.
#[allow(clippy::cast_precision_loss)]
fn recent(mut rows: Vec<Value>, age: i64) -> Vec<Value> {
    let time = |row: &Value| row.get(0).and_then(Value::as_f64);
    if let Some(newest) = rows.iter().filter_map(time).reduce(f64::max) {
        let oldest = newest - age as f64;
        rows.retain(|row| time(row).is_none_or(|t| t >= oldest));
    }
    rows
}

/// Drops the buckets that start more than `age` before the newest one.
fn older_buckets(buckets: &mut Map<String, Value>, age: i64) {
    let start = |key: &String| key.parse::<i64>().ok();
    if let Some(newest) = buckets.keys().filter_map(start).max() {
        let oldest = newest.saturating_sub(age);
        buckets.retain(|key, _| start(key).is_none_or(|s| s >= oldest));
    }
}

/// At most `n` keys per group, those seen last (as the cap `n` of the
/// field); a key with fewer parts groups under empty parts.
fn per_group(keys: Map<String, Value>, group: &PerGroup) -> Map<String, Value> {
    let mut groups: HashMap<String, Map<String, Value>> = HashMap::new();
    for (key, entry) in keys {
        let parts: Vec<&str> = key.split(group.separator.as_str()).collect();
        let name: Vec<&str> = (group.parts.iter())
            .map(|i| parts.get(*i).copied().unwrap_or_default())
            .collect();
        let name = name.join(&group.separator);
        groups.entry(name).or_default().insert(key, entry);
    }
    let mut out = Map::new();
    for members in groups.into_values() {
        out.extend(newest_by(members, group.n, 1));
    }
    out
}
