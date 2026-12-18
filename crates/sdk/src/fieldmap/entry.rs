//! One entry of a field map: where its value comes from (a field, or a
//! path into nested records), the field it goes to, and what it is stored
//! as (as it is, a column type, a whole number, or the rows of a matrix).

use rhai::{Dynamic, ImmutableString};
use serde::Deserialize;
use serde_json::Value;

use crate::loose::Round;
use crate::matrix::{Column, ColumnDef};
use crate::table::Table;

pub(super) struct Entry {
    pub from: Source,
    pub to: ImmutableString,
    pub store: Store,
}

/// A field by name, or a path of fields into nested records (a block's
/// value such as `{out: {term: degree}}`).
pub(super) enum Source {
    Name(ImmutableString),
    Path(Box<[ImmutableString]>),
}

pub(super) enum Store {
    /// The value as it is.
    Raw,
    Column(Column),
    /// As an `int` column, then a whole number (`INT`) where it is one:
    /// for records that leave the script, e.g. as a JSON answer.
    Whole(Column),
    /// The rows of a matrix with the spec of the matrix in the target
    /// field; with `cells`, one row per item (or of a record).
    Matrix(Option<Box<[Cell]>>),
}

/// Where a cell of a row comes from.
pub(super) enum Cell {
    From(Source),
    /// The column's default.
    Default,
    Value(Dynamic),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FromDef {
    Name(String),
    Path(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EntryDef {
    from: FromDef,
    #[serde(default)]
    to: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    default: Option<Value>,
    #[serde(default)]
    round: Option<String>,
    #[serde(default)]
    cells: Option<Vec<Value>>,
}

impl Entry {
    /// The entry of `d`; `to` defaults to a `from` name (a path needs it).
    pub fn parse(mut d: EntryDef) -> Result<Self, String> {
        let store = d.store_def();
        let (from, to) = match (d.from, d.to) {
            (FromDef::Name(name), to) => (Source::Name(name.as_str().into()), to.unwrap_or(name)),
            (FromDef::Path(steps), Some(to)) if !steps.is_empty() => (
                Source::Path(steps.iter().map(|s| s.as_str().into()).collect()),
                to,
            ),
            (FromDef::Path(_), _) => return Err("field map: a path needs steps and `to`".into()),
        };
        let store = store
            .build(&to)
            .map_err(|e| format!("field map '{to}': {e}"))?;
        Ok(Self {
            from,
            to: to.into(),
            store,
        })
    }

    /// `v` as the entry stores it (not for matrix entries).
    pub fn value(&self, v: &Dynamic) -> Dynamic {
        match &self.store {
            Store::Column(column) => column.store(v),
            Store::Whole(column) => whole(column.store(v)),
            Store::Raw | Store::Matrix(_) if v.is_shared() => v.flatten_clone(),
            Store::Raw | Store::Matrix(_) => v.clone(),
        }
    }
}

/// The parts of an entry that say how it stores its value.
struct StoreDef {
    kind: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    categories: Vec<String>,
    default: Option<Value>,
    round: Option<String>,
    cells: Option<Vec<Value>>,
}

impl EntryDef {
    fn store_def(&mut self) -> StoreDef {
        StoreDef {
            kind: self.kind.take(),
            min: self.min,
            max: self.max,
            categories: std::mem::take(&mut self.categories),
            default: self.default.take(),
            round: self.round.take(),
            cells: self.cells.take(),
        }
    }
}

impl StoreDef {
    fn build(mut self, to: &str) -> Result<Store, String> {
        let cells = self.cells.take();
        let Some(kind) = self.kind.take() else {
            if self.min.is_some() || self.max.is_some() || !self.categories.is_empty() {
                return Err("bounds or categories need a type".into());
            }
            return cells.map_or(Ok(Store::Raw), |_| Err("cells need type matrix".into()));
        };
        if kind == "matrix" {
            let cells = cells.map(|c| c.iter().map(cell).collect()).transpose()?;
            return Ok(Store::Matrix(cells));
        }
        if cells.is_some() {
            return Err("cells need type matrix".into());
        }
        let whole = kind == "integer";
        let def = ColumnDef {
            name: to.to_owned(),
            kind: if whole { "int".into() } else { kind },
            min: self.min,
            max: self.max,
            categories: self.categories,
            default: self.default,
            round: self.round,
        };
        let column = Column::parse(def, Round::Truncate, true)?;
        Ok(if whole {
            Store::Whole(column)
        } else {
            Store::Column(column)
        })
    }
}

/// A cell: a field name, a path, `null` (the column's default) or a value.
fn cell(v: &Value) -> Result<Cell, String> {
    Ok(match v {
        Value::Null => Cell::Default,
        Value::String(name) => Cell::From(Source::Name(name.as_str().into())),
        Value::Array(steps) if !steps.is_empty() => Cell::From(Source::Path(
            (steps.iter())
                .map(|s| s.as_str().map(Into::into).ok_or("a path step is a name"))
                .collect::<Result<_, _>>()?,
        )),
        Value::Number(_) | Value::Bool(_) => Cell::Value(crate::scripts::dynamic(v)?),
        _ => return Err(format!("cell {v}: a name, a path, null or a value")),
    })
}

/// A float that is a whole number as an `INT`, else the value as it is.
fn whole(v: Dynamic) -> Dynamic {
    match v.as_float().ok().and_then(crate::loose::whole) {
        Some(i) => Dynamic::from_int(i),
        None => v,
    }
}

impl Source {
    /// The value at this source in a map or map table; `()` when missing.
    pub fn read(&self, source: &Dynamic) -> Dynamic {
        self.read_with(|name| read(source, name))
    }

    /// The same, the first field read with `field`.
    pub fn read_with(&self, field: impl FnOnce(&str) -> Dynamic) -> Dynamic {
        match self {
            Self::Name(name) => field(name),
            Self::Path(steps) => path(&field(&steps[0]), &steps[1..]),
        }
    }
}

/// The value of field `name` of a map or map table; `()` when it has none.
fn read(source: &Dynamic, name: &str) -> Dynamic {
    if let Some(table) = source.read_lock::<Table>() {
        return table.get(name);
    }
    (source.read_lock::<rhai::Map>())
        .and_then(|m| m.get(name).cloned())
        .unwrap_or(Dynamic::UNIT)
}

fn path(value: &Dynamic, steps: &[ImmutableString]) -> Dynamic {
    let Some((first, rest)) = steps.split_first() else {
        return value.clone();
    };
    if rest.is_empty() {
        return read(value, first);
    }
    if let Some(table) = value.read_lock::<Table>() {
        return path(&table.get(first), rest);
    }
    (value.read_lock::<rhai::Map>())
        .and_then(|m| m.get(first.as_str()).map(|v| path(v, rest)))
        .unwrap_or(Dynamic::UNIT)
}
