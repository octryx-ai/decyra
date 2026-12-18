//! `rows` of a `block` entry: a list result as rows, one column per item
//! field, each column named by the last part of its path or as written.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// The rows of a list result: one row per item, a column per field.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RowsOf {
    /// The result (a list of records).
    pub of: String,
    /// The fields of an item, one per column: a path (a field of a record in the item with dots,
    /// `data.id`; the column is named by its last part) or `{column: path}` to name it.
    pub columns: Vec<RowsColumn>,
}

/// A column of `rows`: the item field it holds and its name.
#[derive(schemars::JsonSchema, Clone, Debug)]
#[schemars(untagged)]
pub enum RowsColumn {
    Path(String),
    Named(std::collections::BTreeMap<String, String>),
}

impl RowsColumn {
    /// The item field, with dots.
    pub fn path(&self) -> &str {
        match self {
            Self::Path(path) => path,
            Self::Named(one) => one.values().next().map_or("", String::as_str),
        }
    }

    /// The column's name: as written, else the path's last part.
    pub fn name(&self) -> &str {
        match self {
            Self::Path(path) => path.rsplit('.').next().unwrap_or(path),
            Self::Named(one) => one.keys().next().map_or("", String::as_str),
        }
    }
}

impl<'de> Deserialize<'de> for RowsColumn {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(path) => Ok(Self::Path(path)),
            Value::Object(map) if map.len() == 1 && map.values().all(Value::is_string) => {
                let (name, path) = map.into_iter().next().unwrap_or_default();
                Ok(Self::Named(
                    [(name, path.as_str().unwrap_or_default().to_owned())].into(),
                ))
            }
            other => Err(serde::de::Error::custom(format!(
                "a `rows` column is a path or {{column: path}}, not {other}"
            ))),
        }
    }
}
