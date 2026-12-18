//! A native matrix for rule languages: typed columns
//! (`MatrixSpec`), rows as vectors, record numbers from 1. Values are
//! stored as their column's type (`loose` rules) when a row is added or a
//! cell set; reads and searches compare loosely (text with text, else as
//! numbers). Clones share the rows until one of them changes
//! (`docs/concepts/formula-speed.md`).

mod cells;
mod interned;
mod script;
mod spec;

use std::sync::Arc;

use rhai::{Dynamic, FLOAT};

pub use script::register;
pub use spec::MatrixSpec;
pub use spec::{Column, ColumnDef};

use crate::loose;

type Row = Box<[Dynamic]>;

/// Rows over a column table.
#[derive(Clone)]
pub struct Matrix {
    spec: MatrixSpec,
    rows: Arc<Vec<Row>>,
}

/// Which rows `remove_where` drops.
#[derive(Clone, Copy)]
pub enum Compare {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl Compare {
    pub fn parse(op: &str) -> Result<Self, String> {
        Ok(match op {
            "lt" => Self::Lt,
            "le" => Self::Le,
            "gt" => Self::Gt,
            "ge" => Self::Ge,
            "eq" => Self::Eq,
            "ne" => Self::Ne,
            _ => return Err(format!("compare '{op}' is none of lt, le, gt, ge, eq, ne")),
        })
    }

    fn holds(self, a: &Dynamic, b: &Dynamic) -> bool {
        match self {
            Self::Lt => loose::lt(a, b),
            Self::Le => !loose::lt(b, a),
            Self::Gt => loose::lt(b, a),
            Self::Ge => !loose::lt(a, b),
            Self::Eq => loose::eq(a, b),
            Self::Ne => !loose::eq(a, b),
        }
    }
}

impl Matrix {
    pub fn new(spec: MatrixSpec) -> Self {
        Self {
            spec,
            rows: Arc::default(),
        }
    }

    /// A matrix of `rows` (each a list by column position), up to the row
    /// limit.
    pub fn of_rows<'a>(spec: MatrixSpec, rows: impl IntoIterator<Item = &'a [Dynamic]>) -> Self {
        let mut m = Self::new(spec);
        for row in rows {
            if m.full() {
                break;
            }
            m.push(row);
        }
        m
    }

    pub fn spec(&self) -> &MatrixSpec {
        &self.spec
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn rows(&self) -> impl Iterator<Item = &[Dynamic]> {
        self.rows.iter().map(|r| &**r)
    }

    fn rows_mut(&mut self) -> &mut Vec<Row> {
        Arc::make_mut(&mut self.rows)
    }

    fn full(&self) -> bool {
        self.spec.0.max_rows > 0 && self.rows.len() >= self.spec.0.max_rows
    }

    /// The row index of record number `rec` (1-based, any number).
    fn index(&self, rec: &Dynamic) -> Option<usize> {
        let n = loose::num(rec).trunc();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (n >= 1.0 && n <= self.rows.len() as FLOAT).then(|| n as usize - 1)
    }

    /// The cell, or the column's default outside the rows.
    pub fn value(&self, col: usize, rec: &Dynamic) -> Dynamic {
        match self.index(rec) {
            Some(i) => self.rows[i][col].clone(),
            None => self.spec.0.columns[col].default.clone(),
        }
    }

    /// The record number of the first row from `start` whose cell equals
    /// `v`; 0 when there is none.
    pub fn find(&self, col: usize, v: &Dynamic, start: &Dynamic) -> FLOAT {
        let from = loose::num(start).trunc().max(1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let from = if from.is_nan() { 0 } else { from as usize - 1 };
        let found = (self.rows.iter().enumerate().skip(from)).find(|(_, r)| loose::eq(&r[col], v));
        #[allow(clippy::cast_precision_loss)]
        found.map_or(0.0, |(i, _)| (i + 1) as FLOAT)
    }

    pub fn count(&self, col: usize, v: &Dynamic) -> usize {
        self.rows.iter().filter(|r| loose::eq(&r[col], v)).count()
    }

    /// The largest (`most`) or smallest number of a column; 0 when empty.
    pub fn extreme(&self, col: usize, most: bool) -> FLOAT {
        let mut cells = self.rows.iter().map(|r| loose::num(&r[col]));
        let Some(mut best) = cells.next() else {
            return 0.0;
        };
        for x in cells {
            if (most && x > best) || (!most && x < best) {
                best = x;
            }
        }
        best
    }

    /// The sum of a column, row by row.
    pub fn sum(&self, col: usize) -> FLOAT {
        self.rows.iter().map(|r| loose::num(&r[col])).sum()
    }

    pub fn has_record(&self, rec: &Dynamic) -> bool {
        self.index(rec).is_some()
    }

    /// Stores `v` (as the column's type) into a cell inside the rows.
    pub fn set(&mut self, col: usize, rec: &Dynamic, v: &Dynamic) {
        if let Some(i) = self.index(rec) {
            let stored = self.spec.0.columns[col].store(v);
            self.rows_mut()[i][col] = stored;
        }
    }

    /// Replaces a row inside the rows.
    pub fn set_record(&mut self, rec: &Dynamic, values: &[Dynamic]) {
        if let Some(i) = self.index(rec) {
            let row = self.spec.row(values);
            self.rows_mut()[i] = row;
        }
    }

    /// Adds a row at the end unless the matrix is full.
    pub fn push(&mut self, values: &[Dynamic]) {
        if !self.full() {
            let row = self.spec.row(values);
            self.rows_mut().push(row);
        }
    }

    /// Adds a row written as a record (cells by column name; a column it
    /// does not name has its default, a name that is no column is
    /// ignored). `false`, and nothing added, when `row` is no record.
    pub fn push_record(&mut self, row: &Dynamic) -> bool {
        let named = |cell: Dynamic| (!cell.is_unit()).then_some(cell);
        let cells: Vec<Option<Dynamic>> = if let Some(map) = row.read_lock::<rhai::Map>() {
            let cell = |name: &rhai::ImmutableString| map.get(name.as_str()).cloned();
            self.spec.names().map(|n| cell(n).and_then(named)).collect()
        } else {
            match row.read_lock::<crate::table::Table>() {
                Some(table) if table.is_record() => {
                    let cell = |name: &rhai::ImmutableString| named(table.get(name.as_str()));
                    self.spec.names().map(cell).collect()
                }
                _ => return false,
            }
        };
        self.push_some(&cells);
        true
    }

    /// Adds a row at the end unless the matrix is full; a cell `None` is
    /// its column's default.
    pub fn push_some(&mut self, values: &[Option<Dynamic>]) {
        if !self.full() {
            let row = self.spec.row_some(values);
            self.rows_mut().push(row);
        }
    }

    /// Adds a row in the order of column `col` (descending or ascending,
    /// an equal key before or after the others, as the spec says); rows
    /// beyond the limit are dropped.
    pub fn insert(&mut self, col: usize, values: &[Dynamic]) {
        let row = self.spec.row(values);
        let (descending, new_first) = (self.spec.0.descending, self.spec.0.new_first);
        let key = &row[col];
        let before = |k: &Dynamic| {
            let (a, b) = if descending { (k, key) } else { (key, k) };
            loose::lt(a, b) || (new_first && loose::eq(k, key))
        };
        let at = (self.rows.iter().position(|r| before(&r[col]))).unwrap_or(self.rows.len());
        let max = self.spec.0.max_rows;
        let rows = self.rows_mut();
        rows.insert(at, row);
        if max > 0 && rows.len() > max {
            rows.truncate(max);
        }
    }

    pub fn remove(&mut self, rec: &Dynamic) {
        if let Some(i) = self.index(rec) {
            self.rows_mut().remove(i);
        }
    }

    /// Drops the rows from record number `rec` on.
    pub fn remove_from(&mut self, rec: &Dynamic) {
        if let Some(i) = self.index(rec) {
            self.rows_mut().truncate(i);
        }
    }

    /// Drops the rows whose cell compares to `v` as `op` says.
    pub fn remove_where(&mut self, col: usize, op: Compare, v: &Dynamic) {
        if self.rows.iter().any(|r| op.holds(&r[col], v)) {
            self.rows_mut().retain(|r| !op.holds(&r[col], v));
        }
    }

    pub fn clear(&mut self) {
        if !self.rows.is_empty() {
            self.rows = Arc::default();
        }
    }

    /// Orders the rows by column `col` (stable; loose comparison).
    pub fn sort(&mut self, col: usize, descending: bool) {
        self.rows_mut().sort_by(|a, b| {
            let (a, b) = if descending {
                (&b[col], &a[col])
            } else {
                (&a[col], &b[col])
            };
            if loose::lt(a, b) {
                std::cmp::Ordering::Less
            } else if loose::lt(b, a) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });
    }
}
