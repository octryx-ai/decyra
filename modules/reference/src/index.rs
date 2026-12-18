//! Address indexes over lists in a JSON document of reference data, built
//! once per generation (`indexes` of the datasource). A row is a network
//! (longest prefix wins), a range from a first to a last address, or one
//! address, with a value; the bundle says where in a row they are, so no
//! list format is fixed. Overlapping entries: the most specific (smallest)
//! wins, among equal ones the one `duplicates` names (the first row by
//! default). IPv4 and IPv6 are separate; an IPv4-mapped IPv6 address in a
//! list or a lookup counts as IPv4, or as IPv6 with `mapped: ipv6`. A row
//! that is no address fails the generation, or with `onInvalid: skip` is
//! left out and reported (`skipped`).

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::ops::{RangeInclusive, Sub};

use rangemap::{RangeInclusiveMap, StepLite};
use serde::Deserialize;
use serde_json::{Value, json};

pub use crate::order::Duplicates;
use crate::rows::{Span, rows, span};

/// What a row that is no address, network or range does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OnInvalid {
    /// The generation is not used (default).
    #[default]
    Fail,
    /// The row is left out, counted and logged.
    Skip,
}

/// How an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) counts, in the list
/// and in a lookup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mapped {
    /// As its IPv4 address (default).
    #[default]
    Ipv4,
    /// As an IPv6 address, like Python's `ipaddress`.
    Ipv6,
}

/// How many rows were left out, with the first few and why.
#[derive(Debug, Default)]
pub struct Skipped {
    pub rows: usize,
    pub first: Vec<String>,
}

/// Rows named in `Skipped::first`.
const NAMED: usize = 5;

/// What a row holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Match {
    /// A network `address/length` or one address; host bits are cleared.
    Network,
    /// A range from `first` to `last` (both included).
    Range,
    /// One address.
    Address,
}

/// Where a row holds a field: an array index or an object key.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Column {
    Index(usize),
    Key(String),
}

/// What a match gives: one column, an array or an object of columns.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Pick {
    One(Column),
    Array(Vec<Column>),
    Object(BTreeMap<String, Column>),
}

/// One index of a datasource.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IndexSpec {
    #[serde(rename = "match")]
    pub kind: Match,
    /// Dot path to the rows: an array, or text with one row per line
    /// (blank lines and lines starting with `#` are skipped).
    pub path: String,
    /// With text: splits a line into columns, e.g. `"\t"`.
    pub separator: Option<String>,
    /// `network` and `address`: the column; without it the row itself.
    pub column: Option<Column>,
    /// `range`: the first and last address, as text or as an integer.
    pub first: Option<Column>,
    pub last: Option<Column>,
    /// `range`: 4 or 6 for integer bounds; without it an integer above
    /// 2^32 - 1 is IPv6.
    pub version: Option<Column>,
    /// The value of a match; without it `true`.
    pub value: Option<Pick>,
    /// A row that is no address: `fail` or `skip`.
    #[serde(default, rename = "onInvalid")]
    pub on_invalid: OnInvalid,
    /// Among equally specific entries: `first`, `last`, `min` or `max`.
    #[serde(default)]
    pub duplicates: Duplicates,
    /// IPv4-mapped IPv6 addresses: `ipv4` or `ipv6`.
    #[serde(default)]
    pub mapped: Mapped,
}

impl IndexSpec {
    /// The columns fit the kind of match.
    pub fn check(&self) -> Result<(), String> {
        let ranged = self.first.is_some() && self.last.is_some();
        match self.kind {
            Match::Range if ranged && self.column.is_none() => Ok(()),
            Match::Range => Err("match range needs first and last, not column".into()),
            _ if self.first.is_none() && self.last.is_none() && self.version.is_none() => Ok(()),
            _ => Err("first, last and version are for match range".into()),
        }
    }
}

/// Values by address: ranges of each family, mapped to an interned value.
pub struct IpIndex {
    v4: RangeInclusiveMap<u32, u32>,
    v6: RangeInclusiveMap<u128, u32>,
    values: Vec<Value>,
    rows: usize,
    mapped: Mapped,
    skipped: Skipped,
}

/// A row's span, its value's number and its position.
type Entry<K> = (RangeInclusive<K>, u32, usize);

impl IpIndex {
    pub fn build(spec: &IndexSpec, document: &Value) -> Result<Self, String> {
        let (rows, lines) = rows(spec, document)?;
        let (mut v4, mut v6) = (Vec::new(), Vec::new());
        let mut interned = Interned::default();
        let mut skipped = Skipped::default();
        for (i, row) in rows.iter().enumerate() {
            let span = match span(spec, row) {
                Ok(span) => span,
                Err(error) => {
                    let at = lines
                        .as_ref()
                        .map_or_else(|| format!("row {i}"), |lines| format!("line {}", lines[i]));
                    if spec.on_invalid == OnInvalid::Fail {
                        return Err(format!("{at}: {error}"));
                    }
                    skipped.add(&at, &error);
                    continue;
                }
            };
            let value = interned.number(pick(row, spec.value.as_ref()));
            match span {
                Span::V4(range) => v4.push((range, value, i)),
                Span::V6(range) => v6.push((range, value, i)),
            }
        }
        let ranks = spec.duplicates.ranks(&interned.values);
        let key = |value: u32, row: usize| spec.duplicates.key(&ranks, value, row);
        Ok(Self {
            v4: fill(v4, key),
            v6: fill(v6, key),
            values: interned.values,
            rows: rows.len(),
            mapped: spec.mapped,
            skipped,
        })
    }

    /// The rows left out (`onInvalid: skip`).
    pub fn skipped(&self) -> &Skipped {
        &self.skipped
    }

    /// The value of the most specific entry that holds `ip`.
    pub fn get(&self, ip: IpAddr) -> Option<&Value> {
        let ip = match self.mapped {
            Mapped::Ipv4 => ip.to_canonical(),
            Mapped::Ipv6 => ip,
        };
        let number = match ip {
            IpAddr::V4(v4) => self.v4.get(&u32::from(v4)),
            IpAddr::V6(v6) => self.v6.get(&u128::from(v6)),
        };
        number.and_then(|n| self.values.get(usize::try_from(*n).ok()?))
    }

    /// Rows read, ranges kept (adjacent ones with the same value joined),
    /// distinct values and, when any, rows left out.
    pub fn info(&self) -> Value {
        let ranges = self.v4.len() + self.v6.len();
        let mut info = json!({"rows": self.rows, "ranges": ranges, "values": self.values.len()});
        if self.skipped.rows > 0 {
            info["skipped"] = json!(self.skipped.rows);
        }
        info
    }
}

impl Skipped {
    pub(crate) fn add(&mut self, at: &str, error: &str) {
        self.rows += 1;
        if self.first.len() < NAMED {
            self.first.push(format!("{at}: {error}"));
        }
    }
}

/// Larger entries first, so smaller ones overwrite them; among equal ones
/// the winner (largest `key`) last.
fn fill<K>(
    mut entries: Vec<Entry<K>>,
    key: impl Fn(u32, usize) -> (i64, i64),
) -> RangeInclusiveMap<K, u32>
where
    K: Ord + Copy + StepLite + Sub<Output = K>,
{
    entries
        .sort_by_key(|(range, value, i)| (Reverse(*range.end() - *range.start()), key(*value, *i)));
    let mut map = RangeInclusiveMap::new();
    for (range, value, _) in entries {
        map.insert(range, value);
    }
    map
}

pub(crate) fn pick(row: &Value, value: Option<&Pick>) -> Value {
    match value {
        None => Value::Bool(true),
        Some(Pick::One(column)) => cell(row, Some(column)).clone(),
        Some(Pick::Array(columns)) => columns.iter().map(|c| cell(row, Some(c)).clone()).collect(),
        Some(Pick::Object(columns)) => columns
            .iter()
            .map(|(name, c)| (name.clone(), cell(row, Some(c)).clone()))
            .collect(),
    }
}

/// A row's column; the row itself without one; `null` when missing.
pub(crate) fn cell<'a>(row: &'a Value, column: Option<&Column>) -> &'a Value {
    let found = match column {
        None => Some(row),
        Some(Column::Index(i)) => row.get(*i),
        Some(Column::Key(key)) => row.get(key),
    };
    found.unwrap_or(&Value::Null)
}

/// Equal values stored once.
#[derive(Default)]
pub(crate) struct Interned {
    pub(crate) values: Vec<Value>,
    numbers: HashMap<String, u32>,
}

impl Interned {
    pub(crate) fn number(&mut self, value: Value) -> u32 {
        let next = u32::try_from(self.values.len()).unwrap_or(u32::MAX);
        let number = *self.numbers.entry(value.to_string()).or_insert(next);
        if number == next {
            self.values.push(value);
        }
        number
    }
}
