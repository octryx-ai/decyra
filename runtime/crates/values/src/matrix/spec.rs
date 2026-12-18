//! The column table of a matrix, compiled once: typed columns with ranges,
//! categories and defaults, the row limit and how rows are inserted.

use std::sync::Arc;

use rhai::{Dynamic, FLOAT, ImmutableString};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::Value;

use crate::loose::{self, Round};

/// A compiled column table; clones share it, and two matrices have the
/// same columns when their specs are the same object (equal tables parse
/// to the same object).
#[derive(Clone)]
pub struct MatrixSpec(pub(super) Arc<Inner>);

pub(super) struct Inner {
    pub(super) columns: Vec<Column>,
    by_name: FxHashMap<ImmutableString, usize>,
    /// Rows kept at most; 0 is no limit.
    pub(super) max_rows: usize,
    /// `insert_record` keeps the key column descending (else ascending).
    pub(super) descending: bool,
    /// A new row goes before rows with an equal key (else after them).
    pub(super) new_first: bool,
}

pub struct Column {
    name: ImmutableString,
    kind: Kind,
    pub(super) default: Dynamic,
}

enum Kind {
    Int {
        lo: FLOAT,
        hi: FLOAT,
        round: Round,
    },
    Float {
        lo: Option<FLOAT>,
        hi: Option<FLOAT>,
    },
    Text,
    Bool,
    Category(Vec<Dynamic>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Def {
    columns: Vec<ColumnDef>,
    #[serde(default)]
    max_rows: usize,
    #[serde(default)]
    insert: Option<String>,
    #[serde(default)]
    ties: Option<String>,
    #[serde(default)]
    round: Option<String>,
    #[serde(default = "yes")]
    clamp: bool,
}

fn yes() -> bool {
    true
}

/// A column, or the type a field map stores a value as.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnDef {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub min: Option<FLOAT>,
    #[serde(default)]
    pub max: Option<FLOAT>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub default: Option<Value>,
    /// Rounding of this column (else the table's).
    #[serde(default)]
    pub round: Option<String>,
}

impl MatrixSpec {
    /// Reads a column table (`docs/concepts/formula-speed.md`); every
    /// problem names the column.
    /// Equal tables give one spec (`interned.rs`), so `same` holds for them.
    pub fn parse(value: &Value) -> Result<Self, String> {
        super::interned::interned(value, || Self::parse_new(value))
    }

    fn parse_new(value: &Value) -> Result<Self, String> {
        let def: Def = serde_json::from_value(value.clone()).map_err(|e| format!("matrix: {e}"))?;
        let round = def
            .round
            .as_deref()
            .map_or(Ok(Round::Truncate), Round::parse)?;
        let descending = choice(def.insert.as_deref(), "insert", ["descending", "ascending"])?;
        let new_first = choice(def.ties.as_deref(), "ties", ["newFirst", "newLast"])?;
        let mut columns = Vec::with_capacity(def.columns.len());
        let mut by_name = FxHashMap::default();
        for (i, c) in def.columns.into_iter().enumerate() {
            let name = c.name.clone();
            let column = Column::parse(c, round, def.clamp)
                .map_err(|e| format!("matrix column '{name}': {e}"))?;
            if by_name.insert(column.name.clone(), i).is_some() {
                return Err(format!("matrix column '{name}' occurs twice"));
            }
            columns.push(column);
        }
        Ok(Self(Arc::new(Inner {
            columns,
            by_name,
            max_rows: def.max_rows,
            descending,
            new_first,
        })))
    }

    /// The position of a column.
    pub fn column(&self, name: &str) -> Result<usize, String> {
        (self.0.by_name.get(name).copied()).ok_or_else(|| format!("matrix has no column '{name}'"))
    }

    pub fn names(&self) -> impl Iterator<Item = &ImmutableString> {
        self.0.columns.iter().map(|c| &c.name)
    }

    /// `v` stored as column `col`'s type (`loose` rules), e.g. for typed
    /// variables that reuse the column rules.
    pub fn store(&self, col: usize, v: &Dynamic) -> Dynamic {
        self.0.columns[col].store(v)
    }

    /// The default of column `col`.
    pub fn default_value(&self, col: usize) -> Dynamic {
        self.0.columns[col].default.clone()
    }

    /// Whether both have one column table: equal tables are one spec.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A row of `values` by position, each stored as its column's type;
    /// missing values are the defaults, extra ones are dropped.
    pub(super) fn row(&self, values: &[Dynamic]) -> Box<[Dynamic]> {
        let columns = &self.0.columns;
        (columns.iter().enumerate())
            .map(|(i, c)| {
                values
                    .get(i)
                    .map_or_else(|| c.default.clone(), |v| c.store(v))
            })
            .collect()
    }
}

impl MatrixSpec {
    /// Whether column `col` holds whole numbers (`int`).
    pub fn is_int(&self, col: usize) -> bool {
        (self.0.columns.get(col)).is_some_and(|c| matches!(c.kind, Kind::Int { .. }))
    }

    /// The same with a value per column that may be missing (`None`).
    pub(super) fn row_some(&self, values: &[Option<Dynamic>]) -> Box<[Dynamic]> {
        let columns = &self.0.columns;
        (columns.iter().enumerate())
            .map(|(i, c)| match values.get(i) {
                Some(Some(v)) => c.store(v),
                _ => c.default.clone(),
            })
            .collect()
    }
}

/// `true` for the first of two names (also when none is given).
fn choice(given: Option<&str>, what: &str, [first, second]: [&str; 2]) -> Result<bool, String> {
    match given {
        None => Ok(true),
        Some(x) if x == first => Ok(true),
        Some(x) if x == second => Ok(false),
        Some(x) => Err(format!(
            "matrix: {what} '{x}' is neither {first} nor {second}"
        )),
    }
}

impl Kind {
    fn parse(c: &ColumnDef, round: Round, clamp: bool) -> Result<Self, String> {
        Ok(match c.kind.as_str() {
            "int" => Self::Int {
                lo: c.min.unwrap_or(FLOAT::NEG_INFINITY),
                hi: c.max.unwrap_or(FLOAT::INFINITY),
                round,
            },
            "float" if clamp => Self::Float {
                lo: c.min,
                hi: c.max,
            },
            "float" => Self::Float { lo: None, hi: None },
            "text" => Self::Text,
            "bool" => Self::Bool,
            "category" => Self::Category(
                c.categories
                    .iter()
                    .map(|s| Dynamic::from(s.clone()))
                    .collect(),
            ),
            other => {
                return Err(format!(
                    "type '{other}' is none of int, float, text, bool, category"
                ));
            }
        })
    }
}

impl Column {
    pub fn parse(c: ColumnDef, round: Round, clamp: bool) -> Result<Self, String> {
        let round = c.round.as_deref().map_or(Ok(round), Round::parse)?;
        let kind = Kind::parse(&c, round, clamp)?;
        if !c.categories.is_empty() && !matches!(kind, Kind::Category(_)) {
            return Err("categories need type category".into());
        }
        let mut column = Self {
            name: c.name.into(),
            kind,
            default: Dynamic::UNIT,
        };
        column.default = match (&c.default, &column.kind) {
            (Some(value), Kind::Category(_)) => crate::convert::dynamic(value)?,
            (Some(value), _) => column.store(&crate::convert::dynamic(value)?),
            (None, _) => column.zero(),
        };
        Ok(column)
    }

    fn zero(&self) -> Dynamic {
        match &self.kind {
            Kind::Int { .. } | Kind::Float { .. } => self.store(&Dynamic::from_float(0.0)),
            Kind::Text => Dynamic::from(ImmutableString::new()),
            Kind::Bool => Dynamic::FALSE,
            Kind::Category(names) => names.first().cloned().unwrap_or_else(|| Dynamic::from("")),
        }
    }

    /// `v` stored as this column's type (`loose` rules).
    pub fn store(&self, v: &Dynamic) -> Dynamic {
        match &self.kind {
            Kind::Int { lo, hi, round } => Dynamic::from_float(loose::int_in(v, *lo, *hi, *round)),
            Kind::Float { lo, hi } => Dynamic::from_float(loose::num_in(v, *lo, *hi)),
            Kind::Text => Dynamic::from(loose::text(v)),
            Kind::Bool => Dynamic::from_bool(loose::truth(v)),
            Kind::Category(names) => loose::category(v, names, &self.default),
        }
    }
}
