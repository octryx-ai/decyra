//! The category tables as a bundle declares them (JSON or YAML, a literal
//! or a table reference), read strictly: an unknown field fails the load.

use serde::Deserialize;
use serde_json::Value;

use crate::forms::{NonNumber, NumberText};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Model {
    /// The classifiers: each maps an input value to a name, an index or a number.
    pub classifiers: Vec<Classifier>,
}

/// What a classifier gives for its matching entry.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Target {
    /// The entry's `to` as text.
    #[default]
    Name,
    /// The position of `to` in `categories`.
    Index,
    /// `to` as a number.
    Number,
}

/// Which entry wins when several match.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Precedence {
    /// The first matching entry in table order, whatever its kind.
    #[default]
    Table,
    /// An exact value first; else the first range or wildcard in table order.
    ExactFirst,
    /// Exact values, then ranges, then wildcards; table order within a kind.
    Kinds,
}

/// Overlapping ranges, or one exact value with two targets.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Overlap {
    #[default]
    Error,
    /// The earlier entry wins where they overlap.
    FirstWins,
}

/// Which characters of a value are wildcards.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Wildcards {
    /// None: `*` and `?` are plain characters.
    #[default]
    Off,
    /// `*`: any run of characters, the empty run included.
    Star,
    /// `*` and `?` (exactly one character).
    Glob,
}

impl Wildcards {
    /// Whether `text` holds a wildcard of this mode.
    pub fn in_text(self, text: &str) -> bool {
        match self {
            Self::Off => false,
            Self::Star => text.contains('*'),
            Self::Glob => text.contains(['*', '?']),
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Classifier {
    /// The name of the classifier's value.
    pub name: String,
    /// The field read from the step's records (default: `name`).
    #[serde(default)]
    pub field: Option<String>,
    /// What the classifier gives: `name` (the entry's `to` as text, the default), `index` (the
    /// position of `to` in `categories`) or `number` (`to` as a number).
    #[serde(default)]
    pub target: Target,
    /// The target categories: needed for `index`, checked for `name`.
    #[serde(default)]
    pub categories: Option<Vec<String>>,
    /// Which matching entry wins: `table` (the first in table order, the default), `exactFirst` (an
    /// exact value first, then the first range or wildcard) or `kinds` (exact values, then ranges,
    /// then wildcards).
    #[serde(default)]
    pub precedence: Precedence,
    /// Ranges that overlap: `error` (a load error, the default) or `firstWins` (the earlier entry
    /// wins).
    #[serde(default)]
    pub overlap: Overlap,
    /// A value `a-b` (two decimal numbers) is the inclusive range [a, b].
    #[serde(default)]
    pub numeric_ranges: bool,
    /// The value when no entry matches (a target like `to`).
    #[serde(default)]
    pub default: Option<Value>,
    /// The text of an input number that is no whole number below 1e15.
    #[serde(default)]
    pub number_text: NumberText,
    /// What an input that is no number counts as against ranges.
    #[serde(default)]
    pub non_number: NonNumber,
    /// The entries: source values and the target they map to; a list, or a map class name → value
    /// or list of values (`{lowRisk: L, highRisk: [H, X]}`); a list item `{lookup: {value: class}}`
    /// adds one row per key.
    #[schemars(with = "EntriesForm")]
    pub entries: Vec<Entry>,
}

/// `entries` as written: a list of entries (or `{lookup: …}` items), or a
/// map class name → source value(s).
#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(
    dead_code,
    reason = "only the schema; the short forms are lowered before reading"
)]
pub enum EntriesForm {
    List(Vec<Value>),
    Map(std::collections::BTreeMap<String, Value>),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Entry {
    /// The source values; an empty list matches the empty or missing value.
    #[serde(default)]
    pub values: Vec<String>,
    /// The target: a name, a category (with `index`) or a number (with `number`).
    pub to: Value,
    /// Also the text `true` or `false` (a CSV column).
    #[serde(default, deserialize_with = "flag")]
    #[schemars(with = "bool")]
    pub ignore_case: bool,
    /// Wildcards in the values: `off` (the default), `star` (`*` any run of characters) or `glob`
    /// (`*` and `?`).
    #[serde(default)]
    pub wildcards: Wildcards,
}

/// A boolean, or its text `true` / `false` (a CSV column has no booleans).
fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match Value::deserialize(d)? {
        Value::Bool(b) => Ok(b),
        Value::String(t) if t == "true" => Ok(true),
        Value::String(t) if t == "false" => Ok(false),
        other => Err(serde::de::Error::custom(format!(
            "expected true or false, got {other}"
        ))),
    }
}
