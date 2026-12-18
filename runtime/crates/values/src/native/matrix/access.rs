//! Reads and ordered edits use the same column definitions as typed assignments.
use super::{Arc, Matrix, Value};

impl Matrix {
    #[cfg(feature = "legacy-rhai")]
    pub(crate) fn columns(&self) -> &[super::Column] {
        &self.columns
    }

    #[must_use]
    pub fn with_order(mut self, descending: bool, new_first: bool) -> Self {
        self.descending = descending;
        self.new_first = new_first;
        self
    }

    pub fn insert_ordered(&mut self, column: usize, cells: &[Value]) -> Result<(), String> {
        self.insert(column, cells, self.descending, self.new_first)
    }

    pub fn value(&self, column: usize, record: usize) -> Option<&Value> {
        self.get(column, record)
            .or_else(|| self.columns.get(column).map(super::Column::initial))
    }

    pub fn find(&self, column: usize, value: &Value, start: usize) -> Option<usize> {
        self.rows
            .iter()
            .enumerate()
            .skip(start.saturating_sub(1))
            .find(|(_, row)| row.get(column).is_some_and(|v| v.loose_eq(value)))
            .map(|(i, _)| i + 1)
    }

    pub fn retain(&mut self, keep: impl Fn(&[Value]) -> bool) {
        Arc::make_mut(&mut self.rows).retain(|row| keep(row));
    }
}
