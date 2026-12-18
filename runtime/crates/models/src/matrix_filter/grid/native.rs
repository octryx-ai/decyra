use super::{Column, Grid};
use crate::{Dynamic, Fallible};
#[derive(Default)]
pub struct Resolved {}
impl<'v> Grid<'v> {
    pub fn new(source: &'v Dynamic, columns: &[Column], _: &Resolved) -> Fallible<Self> {
        let mut cells = Vec::new();
        let len = match source {
            Dynamic::Blank => 0,
            Dynamic::Matrix(m) => {
                let at: Vec<_> = columns
                    .iter()
                    .map(|c| m.column(&c.name).or(c.position))
                    .collect();
                for row in m.rows() {
                    cells.extend(at.iter().map(|p| p.and_then(|i| row.get(i)).cloned()));
                }
                m.rows().len()
            }
            Dynamic::List(items) => {
                for (i, row) in items.iter().enumerate() {
                    match row {
                        Dynamic::Record(r) => {
                            cells.extend(columns.iter().map(|c| r.get(&c.name).cloned()));
                        }
                        Dynamic::List(a) => cells.extend(
                            columns
                                .iter()
                                .map(|c| c.position.and_then(|p| a.get(p)).cloned()),
                        ),
                        _ => return Err(format!("row {}: expected a record or a list", i + 1)),
                    }
                }
                items.len()
            }
            _ => return Err("rows: expected a list".into()),
        };
        Ok(Self {
            source,
            len,
            cells,
            width: columns.len(),
        })
    }
    pub fn rows(&self, positions: &[usize]) -> Vec<Dynamic> {
        match self.source {
            Dynamic::Matrix(m) => m
                .rows()
                .enumerate()
                .filter(|(i, _)| positions.binary_search(i).is_ok())
                .map(|(_, r)| Dynamic::List(r.into()))
                .collect(),
            Dynamic::List(a) => positions.iter().map(|&i| a[i].clone()).collect(),
            _ => Vec::new(),
        }
    }
}
