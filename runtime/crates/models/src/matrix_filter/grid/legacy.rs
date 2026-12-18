use super::{Column, Grid};
use std::sync::{Arc, Mutex, PoisonError};

use decyra_values::matrix::{Matrix, MatrixSpec};
use decyra_values::table::Table;
use rhai::Dynamic;

use crate::Fallible;

/// The positions of the used columns in the last matrix spec seen: a
/// list's matrices share one spec, so its names are looked up once.
#[derive(Default)]
pub struct Resolved(Mutex<Option<(MatrixSpec, Positions)>>);

type Positions = Arc<[Option<usize>]>;

impl Resolved {
    /// Per used column: its position in `spec` by name, else its declared
    /// position, else none (the cell is missing).
    fn positions(&self, spec: &MatrixSpec, columns: &[Column]) -> Positions {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((seen, positions)) = &*last
            && seen.same(spec)
        {
            return positions.clone();
        }
        let positions: Positions = (columns.iter())
            .map(|c| spec.column(&c.name).ok().or(c.position))
            .collect();
        *last = Some((spec.clone(), positions.clone()));
        positions
    }
}

impl<'v> Grid<'v> {
    /// The cells of `columns` in every row of `value` (a list or a native
    /// matrix; `()` is no row). The rows themselves are not copied.
    pub fn new(value: &'v Dynamic, columns: &[Column], resolved: &Resolved) -> Fallible<Self> {
        if let Some(m) = value.read_lock::<Matrix>() {
            let at = resolved.positions(m.spec(), columns);
            let mut cells = Vec::with_capacity(m.len() * columns.len());
            for row in m.rows() {
                cells.extend(at.iter().map(|p| p.and_then(|p| row.get(p).cloned())));
            }
            return Ok(Self {
                source: value,
                len: m.len(),
                width: columns.len(),
                cells,
            });
        }
        let mut cells = Vec::new();
        let mut len = 0;
        each_row(value, |row| {
            len += 1;
            fill(row, columns, &mut cells).map_err(|e| format!("row {len}: {e}"))
        })?;
        Ok(Self {
            source: value,
            len,
            width: columns.len(),
            cells,
        })
    }

    /// The rows at `positions` (ascending), copied; a matrix row as the
    /// list of its cells.
    pub fn rows(&self, positions: &[usize]) -> Vec<Dynamic> {
        if let Some(m) = self.source.read_lock::<Matrix>() {
            let rows: Vec<&[Dynamic]> = m.rows().collect();
            return (positions.iter())
                .map(|&p| Dynamic::from_array(rows[p].to_vec()))
                .collect();
        }
        let (mut out, mut at) = (Vec::with_capacity(positions.len()), 0);
        let _ = each_row(self.source, |row| {
            if positions.binary_search(&at).is_ok() {
                out.push(row.clone());
            }
            at += 1;
            Ok(())
        });
        out
    }
}
/// Calls `f` with every row of a list, without copying them.
fn each_row(value: &Dynamic, f: impl FnMut(&Dynamic) -> Fallible<()>) -> Fallible<()> {
    if value.is_unit() {
        return Ok(());
    }
    if let Some(items) = value.read_lock::<rhai::Array>() {
        return items.iter().try_for_each(f);
    }
    match value.read_lock::<Table>() {
        Some(t) if t.slots().is_none() => t.values().iter().try_for_each(f),
        _ => Err("rows: expected a list".into()),
    }
}

fn fill(row: &Dynamic, columns: &[Column], cells: &mut Vec<Option<Dynamic>>) -> Fallible<()> {
    if let Some(table) = row.read_lock::<Table>() {
        if let Some((fields, values)) = table.slots() {
            let at = |c: &Column| fields.slot(&c.name).and_then(|s| values[s].clone());
            cells.extend(columns.iter().map(at));
        } else {
            let values = table.values();
            cells.extend(
                columns
                    .iter()
                    .map(|c| c.position.and_then(|p| values.get(p).cloned())),
            );
        }
        return Ok(());
    }
    if let Some(map) = row.read_lock::<rhai::Map>() {
        cells.extend(columns.iter().map(|c| map.get(c.name.as_str()).cloned()));
        return Ok(());
    }
    if let Some(items) = row.read_lock::<rhai::Array>() {
        cells.extend(
            columns
                .iter()
                .map(|c| c.position.and_then(|p| items.get(p).cloned())),
        );
        return Ok(());
    }
    Err("expected a record or a list".into())
}
