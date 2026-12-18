//! Time indexes over lists of a JSON document of reference data, built once
//! per generation (`timeIndexes` of the datasource), e.g. exchange rates
//! over time. A row holds a key, the start of its validity (`from`) and a
//! value; it is valid until the next row of the same key starts, or until
//! its own `to` (excluded) when that comes first. The rows are sorted per
//! key once; a lookup is one hash and one binary search. Times are
//! milliseconds since the Unix epoch (`moment.rs`).

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::index::{Column, Interned, OnInvalid, Pick, Skipped, cell, pick};
use crate::moment::{Unit, millis};
use crate::nodes::at;

/// The time indexes a datasource declares, by name.
pub type TimeIndexes = BTreeMap<String, TimeIndexSpec>;

/// One time index of a datasource.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TimeIndexSpec {
    /// Dot path to the rows (an array of objects or arrays).
    pub path: String,
    /// The key of a row (text or number); `key` by default.
    #[serde(default = "key")]
    pub key: Column,
    /// Start of validity, included; `from` by default.
    #[serde(default = "from")]
    pub from: Column,
    /// End of validity, excluded; `to` by default. Missing or `null`: open
    /// until the next row of the key.
    #[serde(default = "to")]
    pub to: Column,
    /// What a hit gives: a column, an array or an object of columns;
    /// `value` by default.
    pub value: Option<Pick>,
    /// The unit of `from` and `to` given as numbers; text is ISO 8601.
    #[serde(default)]
    pub unit: Unit,
    /// A row without key or time, with `to` not after `from`, or a second
    /// row of a key with the same `from`: `fail` or `skip`.
    #[serde(default)]
    pub on_invalid: OnInvalid,
}

fn key() -> Column {
    Column::Key("key".into())
}

fn from() -> Column {
    Column::Key("from".into())
}

fn to() -> Column {
    Column::Key("to".into())
}

/// The rows of one key, sorted by `from`; an open end is `i64::MAX`.
#[derive(Default)]
struct Series {
    from: Vec<i64>,
    to: Vec<i64>,
    value: Vec<u32>,
}

/// Values by key and time.
pub struct TimeIndex {
    keys: HashMap<Box<str>, Series>,
    values: Vec<Value>,
    rows: usize,
    skipped: Skipped,
}

/// A row read: key, from, to, value number, position.
type Row = (String, i64, i64, u32, usize);

impl TimeIndex {
    pub fn build(spec: &TimeIndexSpec, document: &Value) -> Result<Self, String> {
        let rows = match at(document, &spec.path) {
            Value::Array(rows) => rows,
            Value::Null => return Err(format!("no rows at '{}'", spec.path)),
            _ => return Err(format!("'{}' is not an array", spec.path)),
        };
        let mut index = Self {
            keys: HashMap::new(),
            values: Vec::new(),
            rows: rows.len(),
            skipped: Skipped::default(),
        };
        let mut interned = Interned::default();
        let mut read = Vec::with_capacity(rows.len());
        let picked = value_of(spec);
        for (i, row) in rows.iter().enumerate() {
            match times(spec, row) {
                Ok((key, from, to)) => {
                    let value = interned.number(pick(row, Some(&picked)));
                    read.push((key, from, to, value, i));
                }
                Err(error) => index.invalid(spec, i, &error)?,
            }
        }
        index.sort(spec, read)?;
        index.values = interned.values;
        Ok(index)
    }

    /// Groups the rows by key, sorted by `from`; a second row of a key
    /// with the same `from` is invalid.
    fn sort(&mut self, spec: &TimeIndexSpec, mut read: Vec<Row>) -> Result<(), String> {
        read.sort_by(|a, b| (&a.0, a.1, a.4).cmp(&(&b.0, b.1, b.4)));
        let mut last: Option<(&str, i64)> = None;
        for (key, from, to, value, i) in &read {
            if last == Some((key.as_str(), *from)) {
                self.invalid(spec, *i, &format!("key {key} starts twice at {from}"))?;
                continue;
            }
            last = Some((key.as_str(), *from));
            let series = self.keys.entry(key.as_str().into()).or_default();
            series.from.push(*from);
            series.to.push(*to);
            series.value.push(*value);
        }
        Ok(())
    }

    fn invalid(&mut self, spec: &TimeIndexSpec, row: usize, error: &str) -> Result<(), String> {
        let at = format!("row {row}");
        if spec.on_invalid == OnInvalid::Fail {
            return Err(format!("{at}: {error}"));
        }
        self.skipped.add(&at, error);
        Ok(())
    }

    /// The value of `key` at `ms`: the last row starting at or before
    /// `ms`, if its `to` is after `ms`.
    pub fn get(&self, key: &str, ms: i64) -> Option<&Value> {
        let series = self.keys.get(key)?;
        let next = series.from.partition_point(|from| *from <= ms);
        let row = next.checked_sub(1)?;
        if ms >= series.to[row] {
            return None;
        }
        self.values.get(usize::try_from(series.value[row]).ok()?)
    }

    /// The rows left out (`onInvalid: skip`).
    pub fn skipped(&self) -> &Skipped {
        &self.skipped
    }

    /// Rows read, keys, distinct values and, when any, rows left out.
    pub fn info(&self) -> Value {
        let mut info =
            json!({"rows": self.rows, "keys": self.keys.len(), "values": self.values.len()});
        if self.skipped.rows > 0 {
            info["skipped"] = json!(self.skipped.rows);
        }
        info
    }
}

fn value_of(spec: &TimeIndexSpec) -> Pick {
    spec.value
        .clone()
        .unwrap_or_else(|| Pick::One(Column::Key("value".into())))
}

/// A key as text: text as it is, a number as its JSON text.
pub(crate) fn key_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The key, start and end of a row.
fn times(spec: &TimeIndexSpec, row: &Value) -> Result<(String, i64, i64), String> {
    let key = cell(row, Some(&spec.key));
    let key = key_text(key).ok_or_else(|| format!("not a key: {key}"))?;
    let from = cell(row, Some(&spec.from));
    let from = millis(from, spec.unit).ok_or_else(|| format!("not a time: {from}"))?;
    let to = match cell(row, Some(&spec.to)) {
        Value::Null => i64::MAX,
        to => millis(to, spec.unit).ok_or_else(|| format!("not a time: {to}"))?,
    };
    if to <= from {
        return Err(format!("to is not after from: {row}"));
    }
    Ok((key, from, to))
}
