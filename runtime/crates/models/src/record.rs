//! A record of named values whose fields every event shares.

use std::sync::Arc;

use decyra_values::table::{Fields, Table};
use rhai::Dynamic;

/// A record of named numbers (fields shared by every event).
pub struct Record {
    fields: Arc<Fields>,
    slots: Vec<usize>,
}

impl Record {
    pub fn new<'n>(names: impl Iterator<Item = &'n str> + Clone) -> Self {
        let fields = Fields::new(names.clone());
        let slots = names.map(|n| fields.slot(n).unwrap_or_default()).collect();
        Self { fields, slots }
    }

    /// The record of `values` (in the order of the names; a later equal
    /// name wins).
    pub fn of(&self, values: impl Iterator<Item = Dynamic>) -> Dynamic {
        self.of_some(values.map(Some))
    }

    /// The same with a value per name that may be left out (`None`): its
    /// name is then no key of the record.
    pub fn of_some(&self, values: impl Iterator<Item = Option<Dynamic>>) -> Dynamic {
        let mut slots: Vec<Option<Dynamic>> = vec![None; self.fields.len()];
        for (&slot, value) in self.slots.iter().zip(values) {
            if value.is_some() {
                slots[slot] = value;
            }
        }
        Table::record(Arc::clone(&self.fields), Arc::new(slots))
    }

    /// The number of names.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether it has no names.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn floats(&self, values: &[f64]) -> Dynamic {
        self.of(values.iter().map(|&x| Dynamic::from_float(x)))
    }
}
