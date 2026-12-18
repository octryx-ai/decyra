//! Every field of the records as `format` writes it, a later record
//! winning a name; with `only` just the names it lists.

use std::sync::Arc;

use decyra_sdk::{Fields, Table};
use rhai::Dynamic;

use super::FormatNode;
use super::one::one;
use crate::tables::Fallible;

/// Where each input slot of a shape goes among the output fields (`None`:
/// not an output field).
type Routes = Vec<Vec<Option<usize>>>;

/// Output fields for a combination of input shapes, and where each input
/// slot goes among them.
pub(super) type Merged = (Vec<Arc<Fields>>, Arc<Fields>, Routes);

impl FormatNode {
    /// Every field of the records, a later record winning a name.
    pub(super) fn all(&self, records: &[Dynamic]) -> Fallible<Dynamic> {
        let tables: Vec<Table> = (records.iter())
            .filter(|r| !r.is_unit())
            .map(|r| {
                r.read_lock::<Table>()
                    .map(|t| t.clone())
                    .ok_or("format: expected records")
            })
            .collect::<Result<_, _>>()?;
        let shapes: Vec<(&Arc<Fields>, &[Option<Dynamic>])> = tables
            .iter()
            .map(|t| t.slots().ok_or("format: expected records, found a list"))
            .collect::<Result<_, _>>()?;
        let (fields, routes) = self.merged(&shapes)?;
        let mut out: Vec<Option<Dynamic>> = vec![None; fields.len()];
        for ((_, values), route) in shapes.iter().zip(&routes) {
            for (value, to) in values.iter().zip(route) {
                if let (Some(v), Some(to)) = (value, *to) {
                    let exact = self.exact.iter().any(|e| e == fields.names()[to].as_str());
                    out[to] = Some(one(self.numbers, v, exact)?);
                }
            }
        }
        Ok(Table::record(fields, Arc::new(out)))
    }

    /// The output fields of these shapes and where each input slot goes.
    fn merged(
        &self,
        shapes: &[(&Arc<Fields>, &[Option<Dynamic>])],
    ) -> Fallible<(Arc<Fields>, Routes)> {
        let same = |(inputs, _, _): &&Merged| {
            inputs.len() == shapes.len()
                && inputs
                    .iter()
                    .zip(shapes)
                    .all(|(a, (b, _))| Arc::ptr_eq(a, b))
        };
        // Read-mostly: concurrent runs share the read lock; only a new
        // shape takes the write lock.
        {
            let known = self.merged.read().map_err(|_| "format: cache poisoned")?;
            if let Some((_, fields, routes)) = known.iter().find(same) {
                return Ok((Arc::clone(fields), routes.clone()));
            }
        }
        let all = Fields::new(
            shapes
                .iter()
                .flat_map(|(f, _)| f.names().iter().map(rhai::ImmutableString::as_str)),
        );
        let routes: Routes = (shapes.iter())
            .map(|(f, _)| f.names().iter().map(|n| all.slot(n)).collect())
            .collect();
        let (fields, routes) = self.select(&all, routes);
        let mut known = self.merged.write().map_err(|_| "format: cache poisoned")?;
        if known.len() >= 8 {
            known.clear();
        }
        known.push((
            shapes.iter().map(|(f, _)| Arc::clone(f)).collect(),
            Arc::clone(&fields),
            routes.clone(),
        ));
        Ok((fields, routes))
    }

    /// With `only`: the fields it names (case-insensitive) and where each
    /// input slot goes among them.
    fn select(&self, all: &Arc<Fields>, routes: Routes) -> (Arc<Fields>, Routes) {
        let Some(only) = &self.only else {
            return (Arc::clone(all), routes);
        };
        let kept: Vec<usize> = (0..all.len())
            .filter(|&i| {
                only.iter()
                    .any(|o| o.eq_ignore_ascii_case(all.names()[i].as_str()))
            })
            .collect();
        let fields = Fields::new(kept.iter().map(|&i| all.names()[i].as_str()));
        let remap: Vec<Option<usize>> = (0..all.len())
            .map(|i| fields.slot(all.names()[i].as_str()))
            .collect();
        let routes = routes
            .into_iter()
            .map(|route| {
                route
                    .into_iter()
                    .map(|to| to.and_then(|to| remap[to]))
                    .collect()
            })
            .collect();
        (fields, routes)
    }
}
