//! Typed rows with one-based record numbers and copy-on-write updates.

mod access;
use super::{DecyraValue as Value, Round};
use serde_json::Value as Json;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum ScalarType {
    Int { min: f64, max: f64, round: Round },
    Float { min: Option<f64>, max: Option<f64> },
    Text,
    Bool,
    Category(Arc<[Arc<str>]>),
}

impl ScalarType {
    pub fn store(&self, value: &Value, default: &Value) -> Value {
        match self {
            Self::Int { min, max, round } => Value::Float(value.int_in(*min, *max, *round)),
            Self::Float { min, max } => Value::Float(value.num_in(*min, *max)),
            Self::Text => Value::Text(value.text()),
            Self::Bool => Value::Bool(value.truth()),
            Self::Category(names) => value.category(names, default),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Column {
    name: Arc<str>,
    kind: ScalarType,
    default: Value,
}

impl Column {
    pub fn new(name: &str, kind: ScalarType, initial: Option<Value>) -> Self {
        let default = match &kind {
            ScalarType::Category(names) => {
                initial.unwrap_or_else(|| Value::Text(names.first().cloned().unwrap_or_default()))
            }
            _ => kind.store(&initial.unwrap_or(Value::Blank), &Value::Blank),
        };
        Self {
            name: name.into(),
            kind,
            default,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn initial(&self) -> &Value {
        &self.default
    }

    pub fn store(&self, value: &Value) -> Value {
        self.kind.store(value, &self.default)
    }

    pub(crate) fn export_int(&self, value: &Value) -> Option<i64> {
        if matches!(self.kind, ScalarType::Int { .. }) {
            let x = value.num();
            if x.fract() == 0.0 && x.abs() < 2.0_f64.powi(63) {
                #[allow(clippy::cast_possible_truncation)]
                return Some(x as i64);
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct Matrix {
    columns: Arc<[Column]>,
    rows: Arc<Vec<Arc<[Value]>>>,
    limit: usize,
    descending: bool,
    new_first: bool,
}

impl Matrix {
    pub fn new(columns: Vec<Column>, limit: usize) -> Result<Self, String> {
        let mut names = std::collections::HashSet::new();
        for column in &columns {
            if !names.insert(&column.name) {
                return Err(format!("duplicate column '{}'", column.name));
            }
        }
        Ok(Self {
            columns: columns.into(),
            rows: Arc::default(),
            limit,
            descending: true,
            new_first: true,
        })
    }

    pub fn record(&self, position: usize) -> Option<super::Record> {
        let row = self.rows.get(position.checked_sub(1)?)?;
        let mut record = super::Record::default();
        for (col, value) in self.columns.iter().zip(row.iter()) {
            record.set(col.name(), value.clone());
        }
        Some(record)
    }

    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name.as_ref() == name)
    }

    pub fn rows(&self) -> impl ExactSizeIterator<Item = &[Value]> {
        self.rows.iter().map(AsRef::as_ref)
    }

    fn row(&self, cells: &[Value]) -> Arc<[Value]> {
        self.columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                cells
                    .get(i)
                    .map_or_else(|| c.default.clone(), |v| c.store(v))
            })
            .collect()
    }

    pub fn push(&mut self, cells: &[Value]) {
        if self.limit == 0 || self.rows.len() < self.limit {
            let row = self.row(cells);
            Arc::make_mut(&mut self.rows).push(row);
        }
    }

    pub fn insert(
        &mut self,
        column: usize,
        cells: &[Value],
        descending: bool,
        new_first: bool,
    ) -> Result<(), String> {
        let row = self.row(cells);
        let key = row.get(column).ok_or("unknown key column")?;
        let index = self
            .rows
            .iter()
            .position(|r| {
                let current = &r[column];
                let (a, b) = if descending {
                    (current, key)
                } else {
                    (key, current)
                };
                a.loose_lt(b) || (new_first && current.loose_eq(key))
            })
            .unwrap_or(self.rows.len());
        let rows = Arc::make_mut(&mut self.rows);
        rows.insert(index, row);
        if self.limit > 0 {
            rows.truncate(self.limit);
        }
        Ok(())
    }

    pub fn get(&self, column: usize, record: usize) -> Option<&Value> {
        let col = self.columns.get(column)?;
        let row = record.checked_sub(1).and_then(|i| self.rows.get(i));
        Some(row.map_or(&col.default, |r| &r[column]))
    }

    pub fn set(&mut self, column: usize, record: usize, value: &Value) -> bool {
        let Some(col) = self.columns.get(column) else {
            return false;
        };
        if record == 0 || record > self.rows.len() {
            return false;
        }
        let row = &mut Arc::make_mut(&mut self.rows)[record - 1];
        Arc::make_mut(row)[column] = col.store(value);
        true
    }

    pub(super) fn to_json(&self) -> Json {
        Json::Array(
            self.rows()
                .map(|row| {
                    Json::Array(
                        self.columns
                            .iter()
                            .zip(row)
                            .map(|(c, x)| c.export_int(x).map_or_else(|| x.to_json(), Json::from))
                            .collect(),
                    )
                })
                .collect(),
        )
    }
}

impl Matrix {
    /// Conform records by column name and lists by position.
    #[must_use]
    pub fn conform(&self, value: &Value) -> Self {
        let mut out = self.clone();
        out.rows = Arc::default();
        match value {
            Value::Matrix(matrix) if Arc::ptr_eq(&self.columns, &matrix.columns) => {
                return matrix.clone();
            }
            Value::Matrix(matrix) => {
                for row in matrix.rows() {
                    out.push(row);
                }
            }
            Value::List(items) => {
                for row in items.iter() {
                    if out.limit > 0 && out.rows.len() >= out.limit {
                        break;
                    }
                    match row {
                        Value::Record(record) => out.push_record(record),
                        Value::List(cells) => out.push(cells),
                        other => out.push(std::slice::from_ref(other)),
                    }
                }
            }
            _ => {}
        }
        out
    }

    pub fn push_record(&mut self, record: &super::Record) {
        if self.limit > 0 && self.rows.len() >= self.limit {
            return;
        }
        let row = self
            .columns
            .iter()
            .map(|c| match record.get(&c.name) {
                None | Some(Value::Blank) => c.default.clone(),
                Some(v) => c.store(v),
            })
            .collect();
        Arc::make_mut(&mut self.rows).push(row);
    }

    pub fn set_record(&mut self, record: usize, cells: &[Value]) -> bool {
        if record == 0 || record > self.rows.len() {
            return false;
        }
        let row = self.row(cells);
        Arc::make_mut(&mut self.rows)[record - 1] = row;
        true
    }

    pub fn insert_at(&mut self, record: usize, cells: &[Value]) -> bool {
        if record == 0 || record > self.rows.len() + 1 {
            return false;
        }
        let row = self.row(cells);
        let rows = Arc::make_mut(&mut self.rows);
        rows.insert(record - 1, row);
        if self.limit > 0 {
            rows.truncate(self.limit);
        }
        true
    }

    pub fn remove(&mut self, record: usize) -> bool {
        if record == 0 || record > self.rows.len() {
            return false;
        }
        Arc::make_mut(&mut self.rows).remove(record - 1);
        true
    }

    pub fn truncate(&mut self, length: usize) {
        if length < self.rows.len() {
            Arc::make_mut(&mut self.rows).truncate(length);
        }
    }

    pub fn add_cell(&mut self, column: usize, record: usize, delta: f64) -> bool {
        let Some(value) = self.get(column, record) else {
            return false;
        };
        if value.text().is_empty() {
            return false;
        }
        self.set(column, record, &Value::Float(value.num() + delta))
    }
}
