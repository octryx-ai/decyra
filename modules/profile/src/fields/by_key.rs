//! Checks and merges of the field types that keep entries per key or id.

use serde_json::Value;

use super::{Field, buckets, history, ids, keyed, outcomes};

/// What the type alone cannot say: e.g. outcomes named twice, a cap of 0.
pub(super) fn check(field: &Field) -> Result<(), String> {
    match field {
        Field::OutcomesByKey {
            outcomes,
            attributes,
            max_age_seconds,
            ..
        } => {
            positive("maxAgeSeconds", *max_age_seconds)?;
            outcomes::check(outcomes, attributes)
        }
        Field::BucketsByKey {
            bucket_seconds,
            keep,
            sums,
            outcomes,
            max_rows,
            ..
        } => {
            positive("maxRows", max_rows.map(usize_to_i64))?;
            buckets::check(*bucket_seconds, *keep, sums, outcomes)
        }
        Field::EventIds { n, keep_seconds } => {
            if n.is_none() && keep_seconds.is_none() {
                return Err("eventIds needs n, keepSeconds or both".into());
            }
            positive("n", n.map(usize_to_i64))?;
            positive("keepSeconds", *keep_seconds)
        }
        _ => Ok(()),
    }
}

fn usize_to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn positive(name: &str, value: Option<i64>) -> Result<(), String> {
    match value {
        Some(v) if v <= 0 => Err(format!("{name} must be positive, got {v}")),
        _ => Ok(()),
    }
}

impl Field {
    /// The field types that keep entries per key or id.
    pub(super) fn merge_keyed(&self, a: &Value, b: &Value) -> Result<Value, String> {
        match self {
            Self::EarliestByKey { .. } => keyed::earliest_by_key(a, b),
            Self::KeyedSet { n } => keyed::keyed_set(a, b, *n),
            Self::BucketsByKey {
                bucket_seconds,
                keep,
                sums,
                outcomes,
                max_rows,
                row_order,
            } => buckets::buckets_by_key(
                a,
                b,
                &buckets::Layout::new(*bucket_seconds, sums, outcomes, *row_order),
                (*keep, *max_rows),
            ),
            Self::OutcomesByKey {
                outcomes,
                n,
                attributes,
                max_age_seconds,
            } => outcomes::outcomes_by_key(
                a,
                b,
                &outcomes::Layout {
                    outcomes,
                    attributes,
                },
                (*n, *max_age_seconds),
            ),
            Self::EventIds { n, keep_seconds } => ids::event_ids(a, b, *n, *keep_seconds),
            Self::Recent { n, by_id: false } => super::collections::recent(a, b, *n),
            Self::Recent { n, by_id: true } => history::recent_by_id(a, b, *n),
            _ => Err("not a field kept per key".into()),
        }
    }
}
