//! The filters compiled: the lists, columns and fields they read as
//! positions, conditions and aggregates in order. An evaluation reads
//! every used cell once, then each filter scans its list and aggregates
//! the rows that pass; a later filter may read an earlier one's output
//! or scan only the rows an earlier one selected (`rows: "@name"`).

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;

use super::cond::{Cond, Forms, Scratch};
use super::config::{self, Model, Scan};
use super::grid::{Grid, View};
use super::names::{Field, Names, RowList};
use super::output::Out;
use crate::Fallible;

mod trace;

pub struct Plan {
    /// One unnamed list, or the named lists of `lists`.
    lists: Vec<RowList>,
    named: bool,
    fields: Vec<Field>,
    filters: Vec<Filter>,
    names: Vec<String>,
    /// How many filters keep their selected rows for a later filter.
    kept: usize,
}

struct Filter {
    list: usize,
    /// The slot of the selected rows it scans (`rows: "@name"`); while
    /// parsing, the producing filter.
    within: Option<usize>,
    /// The slot its selected rows are kept in, when a later filter scans them.
    keep: Option<usize>,
    groups: Vec<Vec<Cond>>,
    scan: Scan,
    count: usize,
    outputs: Vec<Out>,
    /// Fields that read one of its outputs: (field, output in the filter).
    links: Vec<(usize, usize)>,
}

impl Plan {
    /// The plan of a model, checked strictly.
    pub fn parse(model: &serde_json::Value) -> Fallible<Self> {
        let model = &super::lower(model)?;
        let mut object = model
            .as_object()
            .ok_or("the model is not an object")?
            .clone();
        super::defaults::apply(&mut object)?;
        let model: Model = crate::parse_config(&object)?;
        let forms = Forms {
            number_text: model.number_text,
            non_number: model.non_number,
        };
        let mut slots = Names::new(&model)?;
        let mut filters = Vec::with_capacity(model.filters.len());
        for (i, f) in model.filters.iter().enumerate() {
            let filter =
                Filter::new(f, &mut slots, forms).map_err(|e| format!("filter {i}: {e}"))?;
            filters.push(filter);
        }
        let (lists, fields, names) = slots.finish();
        link(&mut filters, &fields);
        Ok(Self {
            named: !model.lists.is_empty(),
            lists,
            fields,
            kept: keep(&mut filters),
            filters,
            names,
        })
    }

    /// The fields the model reads, in order: a field of `from` by name,
    /// `None` for an earlier output (`@name`).
    pub fn fields(&self) -> Vec<Option<String>> {
        (self.fields.iter())
            .map(|f| match f {
                Field::From(name) => Some(name.clone()),
                Field::Output(_) => None,
            })
            .collect()
    }

    /// Whether the model reads any field of `from`.
    pub fn reads_from(&self) -> bool {
        self.fields.iter().any(|f| matches!(f, Field::From(_)))
    }

    /// The names of the lists `rows` holds; `None` for one unnamed list.
    pub fn lists(&self) -> Option<impl Iterator<Item = &str>> {
        (self.named).then(|| self.lists.iter().filter_map(|l| l.name.as_deref()))
    }

    /// The output names, in order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The outputs for the rows (one list, or a record of the named lists)
    /// and the values of the fields (`None` for an output that is kept).
    pub fn evaluate(
        &self,
        rows: &Dynamic,
        vars: Vec<Option<Dynamic>>,
    ) -> Fallible<Vec<Option<Dynamic>>> {
        self.evaluate_seen(rows, vars, |_, _, _| {})
    }

    /// As `evaluate`; `seen` is told, per filter in order, the rows it
    /// looked at and the grid positions of those that passed.
    fn evaluate_seen(
        &self,
        rows: &Dynamic,
        mut vars: Vec<Option<Dynamic>>,
        seen: impl FnMut(usize, View, &[usize]),
    ) -> Fallible<Vec<Option<Dynamic>>> {
        let unit = Dynamic::UNIT;
        #[cfg(feature = "legacy-rhai")]
        let map = rows.read_lock::<rhai::Map>();
        #[cfg(feature = "legacy-rhai")]
        let table = rows.read_lock::<decyra_values::table::Table>();
        let grids = (self.lists.iter())
            .map(|l| {
                let source = match &l.name {
                    Some(name) if self.named => {
                        #[cfg(feature = "legacy-rhai")]
                        let member =
                            super::names::member(map.as_deref(), table.as_deref(), rows, name);
                        #[cfg(not(feature = "legacy-rhai"))]
                        let member = crate::native::member(rows, name);
                        member.map_err(|e| format!("rows: {e}"))?.unwrap_or(&unit)
                    }
                    _ => rows,
                };
                Grid::new(source, &l.columns, &l.resolved).map_err(|e| match &l.name {
                    Some(name) => format!("rows '{name}': {e}"),
                    None => e,
                })
            })
            .collect::<Fallible<Vec<_>>>()?;
        Ok(self.run(&grids, &mut vars, seen))
    }

    /// The filters in order over the grids of the lists.
    fn run(
        &self,
        grids: &[Grid],
        vars: &mut [Option<Dynamic>],
        mut seen: impl FnMut(usize, View, &[usize]),
    ) -> Vec<Option<Dynamic>> {
        let mut scratch = Scratch::default();
        let mut passed = Vec::new();
        let mut kept: Vec<Vec<usize>> = vec![Vec::new(); self.kept];
        let mut out = Vec::with_capacity(self.names.len());
        for (n, filter) in self.filters.iter().enumerate() {
            let view = View::new(
                &grids[filter.list],
                filter.within.map(|s| kept[s].as_slice()),
            );
            filter.scan(view, vars, &mut scratch, &mut passed);
            seen(n, view, &passed);
            let start = out.len();
            out.extend(filter.outputs.iter().map(|o| o.value(view, &passed, vars)));
            if let Some(slot) = filter.keep {
                kept[slot].clone_from(&passed);
            }
            for &(slot, k) in &filter.links {
                vars[slot].clone_from(&out[start + k]);
            }
        }
        out
    }
}

/// Gives each filter the fields that read its outputs.
fn link(filters: &mut [Filter], fields: &[Field]) {
    let mut first = 0;
    for filter in filters {
        let mine = first..first + filter.outputs.len();
        filter.links = (fields.iter().enumerate())
            .filter_map(|(slot, f)| match f {
                Field::Output(o) if mine.contains(o) => Some((slot, o - first)),
                _ => None,
            })
            .collect();
        first = mine.end;
    }
}

/// Gives each filter whose rows a later one scans a slot to keep them in,
/// and the later one that slot; the number of slots.
fn keep(filters: &mut [Filter]) -> usize {
    let mut slots = 0;
    for i in 0..filters.len() {
        if let Some(producer) = filters[i].within {
            let slot = *filters[producer].keep.get_or_insert_with(|| {
                slots += 1;
                slots - 1
            });
            filters[i].within = Some(slot);
        }
    }
    slots
}

impl Filter {
    fn new(f: &config::Filter, slots: &mut Names<'_>, forms: Forms) -> Fallible<Self> {
        let source = slots.list(f.rows.as_deref())?;
        slots.seal();
        let groups = (f.when.iter())
            .map(|g| {
                g.iter()
                    .map(|c| Cond::new(c, slots, forms))
                    .collect::<Fallible<Vec<_>>>()
            })
            .collect::<Fallible<Vec<_>>>()?;
        let mut outputs = Vec::new();
        for o in &f.outputs {
            outputs.push(Out::new(o, slots, forms)?);
            slots.output(&o.name, o.op)?;
        }
        Ok(Self {
            list: source.list,
            within: source.within,
            keep: None,
            groups,
            scan: f.scan,
            count: f.count,
            outputs,
            links: Vec::new(),
        })
    }

    /// The rows of the view that pass, in order, as grid positions.
    fn scan(&self, view: View, vars: &[Option<Dynamic>], s: &mut Scratch, passed: &mut Vec<usize>) {
        let (rows, limit) = self.range(view.len());
        // Two instances, so a scan of every row pays no lookup per row.
        match view.within() {
            None => self.pass(view.grid(), rows, limit, vars, s, passed),
            Some(within) => {
                let rows = within[rows].iter().copied();
                self.pass(view.grid(), rows, limit, vars, s, passed);
            }
        }
    }

    /// The `rows` (grid positions) that pass.
    fn pass(
        &self,
        grid: &Grid,
        rows: impl Iterator<Item = usize>,
        limit: usize,
        vars: &[Option<Dynamic>],
        s: &mut Scratch,
        passed: &mut Vec<usize>,
    ) {
        passed.clear();
        let sides: Vec<Vec<_>> = (self.groups.iter())
            .map(|g| g.iter().map(|c| c.sides(vars)).collect())
            .collect();
        for row in rows {
            let pass = self.groups.is_empty()
                || (self.groups.iter().zip(&sides)).any(|(g, gs)| {
                    g.iter()
                        .zip(gs)
                        .all(|(c, cs)| c.holds(grid, row, vars, cs, s))
                });
            if pass {
                passed.push(row);
                if self.scan == Scan::StopAfter && passed.len() == limit {
                    break;
                }
            }
        }
    }

    /// The view rows in the range of `scan`/`count` over `n` rows, and
    /// the number of rows `stopAfter` stops at.
    fn range(&self, n: usize) -> (std::ops::Range<usize>, usize) {
        let limit = if self.count == 0 {
            n
        } else {
            self.count.min(n)
        };
        let rows = match self.scan {
            Scan::First => 0..limit,
            Scan::Last => n - limit..n,
            Scan::StopAfter => 0..n,
        };
        (rows, limit)
    }
}
