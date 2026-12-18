//! What the input contracts saw, per entrypoint and field: fields they do
//! not name (with guessed types) and values that broke their type (with
//! what happened to them). Names and counts only, never values; bounded.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::registry::Registry;
use serde_json::{Value, json};

/// Counts by entrypoint and field, then by a short word (type or action).
type Seen = BTreeMap<(String, String), BTreeMap<&'static str, u64>>;

const MAX_FIELDS: usize = 1_000;

/// Both counts; the contracts of a revision share them with the metrics.
#[derive(Default)]
pub struct FieldCounts {
    pub unknown: UnknownFields,
    pub invalid: InvalidFields,
}

/// Fields that arrived without being in a contract, per entrypoint, with
/// how often each type was guessed.
#[derive(Default)]
pub struct UnknownFields(Mutex<Seen>);

impl UnknownFields {
    pub(crate) fn record(&self, entrypoint: &str, field: &str, guess: &'static str) {
        count(&self.0, entrypoint, field, guess);
    }

    /// `[{entrypoint, field, guesses: {type: count}}]`.
    pub fn report(&self) -> Value {
        rows(&self.0, "guesses")
    }
}

/// `action`: `rejected`, `dropped`, `emptied` or `kept` (the field's `onInvalid`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
struct Invalid {
    entrypoint: String,
    field: String,
    action: &'static str,
}

/// Values of named fields that broke their type, per entrypoint and field,
/// by what happened to them; also as `decyra_invalid_fields_total`.
#[derive(Default)]
pub struct InvalidFields {
    seen: Mutex<Seen>,
    series: Family<Invalid, Counter>,
}

impl InvalidFields {
    pub(crate) fn register(&self, registry: &mut Registry) {
        registry.register(
            "invalid_fields",
            "Invalid input values by entrypoint, field and action (rejected, dropped, emptied, kept)",
            self.series.clone(),
        );
    }

    pub(crate) fn record(&self, entrypoint: &str, field: &str, action: &'static str) {
        count(&self.seen, entrypoint, field, action);
        let labels = Invalid {
            entrypoint: entrypoint.to_owned(),
            field: field.to_owned(),
            action,
        };
        self.series.get_or_create(&labels).inc();
    }

    /// `[{entrypoint, field, actions: {action: count}}]`.
    pub fn report(&self) -> Value {
        rows(&self.seen, "actions")
    }
}

fn count(seen: &Mutex<Seen>, entrypoint: &str, field: &str, word: &'static str) {
    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (entrypoint.to_owned(), field.to_owned());
    if seen.len() >= MAX_FIELDS && !seen.contains_key(&key) {
        return;
    }
    *seen.entry(key).or_default().entry(word).or_default() += 1;
}

fn rows(seen: &Mutex<Seen>, counts: &str) -> Value {
    let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    let rows = seen.iter().map(|((entrypoint, field), words)| {
        json!({"entrypoint": entrypoint, "field": field, counts: words})
    });
    Value::Array(rows.collect())
}
