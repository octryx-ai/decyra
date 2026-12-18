//! The names a model reads, collected while its filters compile: the
//! row lists and their used columns, the fields of `from`, and the
//! outputs a later filter may read as `@name` (as a field, or as its
//! rows with `rows: "@name"`).

#[cfg(feature = "legacy-rhai")]
use crate::Dynamic;
use crate::ImmutableString;
#[cfg(feature = "legacy-rhai")]
use decyra_values::table::Table;

use super::cond::Slots;
use super::config::{Aggregate, Model};
use super::grid::{Column, Resolved};
use crate::Fallible;

/// A list of rows: its name (none for the single list of a model without
/// `lists`), its declared column names and the columns the filters use.
pub struct RowList {
    pub name: Option<String>,
    declared: Vec<String>,
    pub columns: Vec<Column>,
    /// The used columns' positions in a native matrix.
    pub resolved: Resolved,
}

/// A field the filters read.
#[derive(PartialEq, Eq)]
pub enum Field {
    /// A field of `from`.
    From(String),
    /// An output of an earlier filter (its position over all outputs).
    Output(usize),
}

/// Where an output comes from: its filter, the list that filter scans,
/// and whether it gives the rows (op `rows`).
#[derive(Clone, Copy)]
struct Origin {
    filter: usize,
    list: usize,
    rows: bool,
}

/// The rows a filter scans: a list, and the filter whose selected rows
/// it is limited to (`rows: "@name"`).
pub struct Source {
    pub list: usize,
    pub within: Option<usize>,
}

pub struct Names<'m> {
    model: &'m Model,
    lists: Vec<RowList>,
    current: usize,
    /// The filters started so far.
    started: usize,
    fields: Vec<Field>,
    outputs: Vec<String>,
    origins: Vec<Origin>,
    /// The outputs of the filters before the current one.
    visible: usize,
}

impl<'m> Names<'m> {
    pub fn new(model: &'m Model) -> Fallible<Self> {
        let lists = if model.lists.is_empty() {
            vec![RowList::new(None, &model.columns)]
        } else {
            if !model.columns.is_empty() {
                return Err("with `lists`, each list declares its `columns`".into());
            }
            let mut lists: Vec<RowList> = Vec::new();
            for l in &model.lists {
                if l.name.is_empty()
                    || l.name.starts_with('@')
                    || lists.iter().any(|k| k.name.as_ref() == Some(&l.name))
                {
                    return Err(format!(
                        "list '{}': the name is empty, starts with '@' or is not unique",
                        l.name
                    ));
                }
                lists.push(RowList::new(Some(&l.name), &l.columns));
            }
            lists
        };
        Ok(Self {
            model,
            lists,
            current: 0,
            started: 0,
            fields: Vec::new(),
            outputs: Vec::new(),
            origins: Vec::new(),
            visible: 0,
        })
    }

    /// Starts the next filter: makes the list it names (`rows`) the
    /// current one; `@name` names the rows an earlier filter selected,
    /// which keep the columns of that filter's list.
    pub fn list(&mut self, rows: Option<&str>) -> Fallible<Source> {
        let filter = self.started;
        self.started += 1;
        if let Some(output) = rows.and_then(|r| r.strip_prefix('@')) {
            let origin = self.rows_of(output, filter)?;
            self.current = origin.list;
            return Ok(Source {
                list: origin.list,
                within: Some(origin.filter),
            });
        }
        self.current = match (rows, self.model.lists.is_empty()) {
            (None, true) => 0,
            (Some(_), true) => {
                return Err("`rows` names a list of `lists` or an earlier `@output`".into());
            }
            (None, false) => return Err("with `lists`, every filter names its `rows`".into()),
            (Some(name), false) => (self.lists.iter())
                .position(|l| l.name.as_deref() == Some(name))
                .ok_or_else(|| format!("rows: no list '{name}'"))?,
        };
        Ok(Source {
            list: self.current,
            within: None,
        })
    }

    /// The origin of the output `name` that `rows: "@name"` of the
    /// filter at `filter` names: an earlier filter's `rows` output.
    fn rows_of(&self, name: &str, filter: usize) -> Fallible<Origin> {
        match self.outputs.iter().position(|o| o == name) {
            Some(i) if self.origins[i].rows => Ok(self.origins[i]),
            Some(_) => Err(format!("rows: '@{name}' is no output with op `rows`")),
            None if (self.model.filters[filter..].iter())
                .flat_map(|f| &f.outputs)
                .any(|o| o.name == name) =>
            {
                Err(format!(
                    "rows: '@{name}' is an output of this or a later filter"
                ))
            }
            None => Err(format!("rows: no output '@{name}'")),
        }
    }

    /// Starts a filter: from now on, `@name` reads the outputs so far.
    pub fn seal(&mut self) {
        self.visible = self.outputs.len();
    }

    /// Declares an output of the current filter, its name unique over
    /// all filters.
    pub fn output(&mut self, name: &str, op: Aggregate) -> Fallible<()> {
        if name.is_empty() || self.outputs.iter().any(|o| o == name) {
            return Err(format!("output '{name}': the name is empty or not unique"));
        }
        self.outputs.push(name.to_owned());
        self.origins.push(Origin {
            filter: self.started - 1,
            list: self.current,
            rows: op == Aggregate::Rows,
        });
        Ok(())
    }

    pub fn finish(self) -> (Vec<RowList>, Vec<Field>, Vec<String>) {
        (self.lists, self.fields, self.outputs)
    }
}

impl Slots for Names<'_> {
    fn column(&mut self, name: &str) -> usize {
        let list = &mut self.lists[self.current];
        if let Some(i) = list.columns.iter().position(|c| c.name.as_str() == name) {
            return i;
        }
        let position = list.declared.iter().position(|c| c == name);
        list.columns.push(Column {
            name: ImmutableString::from(name),
            position,
        });
        list.columns.len() - 1
    }

    fn field(&mut self, name: &str) -> Fallible<usize> {
        let field = match name.strip_prefix('@') {
            Some(output) => Field::Output(
                (self.outputs[..self.visible].iter())
                    .position(|o| o == output)
                    .ok_or_else(|| format!("'{name}' is no output of an earlier filter"))?,
            ),
            None => Field::From(name.to_owned()),
        };
        if let Some(i) = self.fields.iter().position(|f| *f == field) {
            return Ok(i);
        }
        self.fields.push(field);
        Ok(self.fields.len() - 1)
    }
}

impl RowList {
    fn new(name: Option<&String>, declared: &[String]) -> Self {
        Self {
            name: name.cloned(),
            declared: declared.to_vec(),
            columns: Vec::new(),
            resolved: Resolved::default(),
        }
    }
}

/// The list `name` of the step's `rows` record (`None`: no such list);
/// `map` and `table` are the record read as either kind.
#[cfg(feature = "legacy-rhai")]
pub fn member<'a>(
    map: Option<&'a rhai::Map>,
    table: Option<&'a Table>,
    rows: &Dynamic,
    name: &str,
) -> Fallible<Option<&'a Dynamic>> {
    if let Some(map) = map {
        return Ok(map.get(name));
    }
    if let Some((fields, values)) = table.and_then(Table::slots) {
        return Ok(fields.slot(name).and_then(|s| values[s].as_ref()));
    }
    if rows.is_unit() {
        return Ok(None);
    }
    Err("expected a record of the named lists".into())
}
