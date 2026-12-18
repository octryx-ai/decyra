//! The rows of one evaluation: the cells of the columns the filters read,
//! looked up once per row (a record by name, a list by the position in
//! `columns`, a native matrix by its column names) into one flat vector.

use crate::{Dynamic, ImmutableString};

#[cfg(feature = "legacy-rhai")]
mod legacy;
#[cfg(feature = "legacy-rhai")]
pub use legacy::Resolved;
#[cfg(not(feature = "legacy-rhai"))]
mod native;
#[cfg(not(feature = "legacy-rhai"))]
pub use native::Resolved;

pub struct Grid<'v> {
    source: &'v Dynamic,
    len: usize,
    width: usize,
    cells: Vec<Option<Dynamic>>,
}

/// The rows a filter scans: every row of a grid, or only the rows an
/// earlier filter selected (`rows: "@name"`, grid positions ascending).
/// The rows that pass are kept as grid positions; row numbers count in
/// the view.
#[derive(Clone, Copy)]
pub struct View<'a, 'v> {
    grid: &'a Grid<'v>,
    within: Option<&'a [usize]>,
}

impl<'a, 'v> View<'a, 'v> {
    pub fn new(grid: &'a Grid<'v>, within: Option<&'a [usize]>) -> Self {
        Self { grid, within }
    }

    pub fn grid(self) -> &'a Grid<'v> {
        self.grid
    }

    pub fn len(self) -> usize {
        self.within.map_or(self.grid.len, <[usize]>::len)
    }

    pub fn within(self) -> Option<&'a [usize]> {
        self.within
    }

    /// The position in the view of the grid row `at`, one of its rows.
    pub fn number(self, at: usize) -> usize {
        self.within
            .map_or(at, |w| w.binary_search(&at).unwrap_or_default())
    }
}

/// Where a used column is found.
pub struct Column {
    pub name: ImmutableString,
    /// Its position in `columns`, for rows that are lists.
    pub position: Option<usize>,
}

impl Grid<'_> {
    pub fn cell(&self, row: usize, column: usize) -> Option<&Dynamic> {
        self.cells[row * self.width + column].as_ref()
    }
}
