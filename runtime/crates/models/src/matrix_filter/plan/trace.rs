//! What the filters did with the rows of one evaluation: the rows of every
//! list as the filters saw them, and per filter how many rows it looked at
//! and which of them counted.

use crate::Dynamic;
use serde_json::{Map, Value, json};

use super::Plan;
use crate::Fallible;
use crate::matrix_filter::grid::View;

impl Plan {
    /// `{lists: {name: [row, …]}, filters: [{list, looked, counted}]}` for
    /// the rows and field values `evaluate` takes. A row is the list of its
    /// cells or a record, as it was handed in; `counted` are positions in
    /// the list's rows, `looked` how many rows the filter looked at (its
    /// `scan` and `count`, or the rows an earlier filter selected). The
    /// unnamed list of a model without `lists` is "".
    pub fn trace(&self, rows: &Dynamic, vars: Vec<Option<Dynamic>>) -> Fallible<Value> {
        let name = |list: usize| self.lists[list].name.clone().unwrap_or_default();
        let mut lists: Map<String, Value> = Map::new();
        let mut filters = Vec::with_capacity(self.filters.len());
        self.evaluate_seen(rows, vars, |n, view: View, passed: &[usize]| {
            let list = name(self.filters[n].list);
            lists.entry(list.clone()).or_insert_with(|| {
                let grid = view.grid();
                let all: Vec<usize> = (0..View::new(grid, None).len()).collect();
                let rows = grid.rows(&all);
                let json = |row: &Dynamic| crate::json_value(row);
                Value::Array(rows.iter().map(json).collect())
            });
            filters.push(json!({"list": list, "looked": view.len(), "counted": passed}));
        })?;
        Ok(json!({"lists": lists, "filters": filters}))
    }
}
