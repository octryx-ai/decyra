//! A value written into a matrix field: the rows of a list (or of a
//! matrix), or with `cells` one row per item of a list or one row of a
//! record, each cell read from the item. The matrix keeps the spec of the
//! matrix already in the field, so it stays the same matrix type.

use rhai::Dynamic;

use super::entry::Cell;
use crate::loose::with_items;
use crate::matrix::{Matrix, MatrixSpec};

/// The matrix of `value` over `spec`.
pub(super) fn matrix(spec: MatrixSpec, value: &Dynamic, cells: Option<&[Cell]>) -> Matrix {
    if let Some(m) = value.read_lock::<Matrix>() {
        if cells.is_none() && m.spec().same(&spec) {
            return m.clone();
        }
        return Matrix::of_rows(spec, m.rows());
    }
    let mut m = Matrix::new(spec);
    let listed = with_items(value, |items| {
        for item in items {
            row(&mut m, item, cells);
        }
    });
    if listed.is_none() && cells.is_some() {
        row(&mut m, value, cells);
    }
    m
}

/// Adds the row of one item: its cells as `cells` say, else the item's
/// items (a list) or the item itself as the only cell.
fn row(m: &mut Matrix, item: &Dynamic, cells: Option<&[Cell]>) {
    let Some(cells) = cells else {
        if with_items(item, |values| m.push(values)).is_none() {
            m.push(std::slice::from_ref(item));
        }
        return;
    };
    let values: Vec<Option<Dynamic>> = (cells.iter())
        .map(|c| match c {
            Cell::From(source) => Some(source.read(item)).filter(|v| !v.is_unit()),
            Cell::Default => None,
            Cell::Value(v) => Some(v.clone()),
        })
        .collect();
    m.push_some(&values);
}
