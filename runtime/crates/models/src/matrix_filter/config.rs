//! The filters as a bundle declares them (JSON or YAML, a literal or a
//! table reference), read strictly: an unknown field fails the load.

use serde::Deserialize;
use serde_json::Value;

use crate::classify::Wildcards;
use crate::forms::{NonNumber, NumberText};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Model {
    /// The column names of rows that are lists (by position).
    #[serde(default)]
    pub columns: Vec<String>,
    /// Named row lists: the step's `rows` is then a record of lists, and
    /// each filter names its list.
    #[serde(default)]
    pub lists: Vec<RowList>,
    /// The text of a number that is no whole number below 1e15.
    #[serde(default)]
    pub number_text: NumberText,
    /// What a cell or field that is no number counts as where a number
    /// is read.
    #[serde(default)]
    pub non_number: NonNumber,
    /// The filters, in order: each scans rows, keeps those its conditions let pass and gives its
    /// outputs; a later filter reads an earlier one's output as `@name`.
    pub filters: Vec<Filter>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RowList {
    /// The list's name: the field of the step's `rows` record that holds its rows.
    pub name: String,
    /// The column names of rows that are lists (by position); in the query form without it, the
    /// columns of the table type `types` declares for the list's name.
    #[serde(default)]
    pub columns: Vec<String>,
}

/// Which rows a filter looks at, in list order.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Scan {
    /// The first `count` rows (every row when `count` is 0).
    #[default]
    First,
    /// The last `count` rows (every row when `count` is 0).
    Last,
    /// Every row until `count` rows have passed (all when `count` is 0).
    StopAfter,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Filter {
    /// The named list the filter scans (with `lists`), or `@name`: the
    /// rows an earlier filter's `rows` output selected.
    #[serde(default)]
    pub rows: Option<String>,
    /// Groups of conditions: a row passes when every condition of one
    /// group holds; no group lets every row pass.
    #[serde(default)]
    pub when: Vec<Vec<Condition>>,
    /// Which rows are looked at: `first` (the first `count`, the default), `last` (the last
    /// `count`) or `stopAfter` (until `count` rows passed).
    #[serde(default)]
    pub scan: Scan,
    /// The number of rows `scan` takes; 0 (the default) is every row.
    #[serde(default)]
    pub count: usize,
    /// The values the filter gives from the rows that pass.
    pub outputs: Vec<Output>,
}

/// What the condition compares of a row's column.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Pre {
    /// The column's value.
    #[default]
    Value,
    /// `|column - of|`.
    AbsDiff,
    /// `max(0, of - column)`.
    PosDiff,
    /// The number of characters of the column's text.
    Len,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    NotIn,
    Contains,
    NotContains,
    BeginsWith,
    EndsWith,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Compare {
    #[default]
    Text,
    Number,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Condition {
    /// The column of the row the condition reads.
    pub column: String,
    /// What is compared: `value` (the column, the default), `absDiff` (`|column - of|`), `posDiff`
    /// (`max(0, of - column)`) or `len` (the number of characters).
    #[serde(default)]
    pub pre: Pre,
    /// The field of `from` that `absDiff` / `posDiff` subtract.
    #[serde(default)]
    pub of: Option<String>,
    /// The comparison: `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `in`, `notIn`, `contains`,
    /// `notContains`, `beginsWith`, `endsWith`.
    pub op: Op,
    /// The right side: a literal, a list (for `in`), or a field of `from`.
    #[serde(default)]
    pub value: Option<Value>,
    /// The right side of `in` / `notIn` as a list.
    #[serde(default)]
    pub values: Option<Vec<Value>>,
    /// A field of `from` as the right side (instead of `value`).
    #[serde(default)]
    pub field: Option<String>,
    /// `number` or `text`; a difference is always a number.
    #[serde(default)]
    pub compare: Compare,
    /// Compares texts without regard to case.
    #[serde(default)]
    pub ignore_case: bool,
    /// In `eq` / `ne` / `in` / `notIn`: wildcards in the right side.
    #[serde(default)]
    pub wildcards: Wildcards,
    /// The column holds names of these categories: a right side that is
    /// a whole number and no name compares the name's position.
    #[serde(default)]
    pub categories: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Aggregate {
    Count,
    Signal,
    Distinct,
    Min,
    Max,
    Last,
    Sum,
    BoundedSum,
    Mean,
    Stddev,
    Zscore,
    Text,
    Rows,
    Values,
    LastRow,
    RowNumbers,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Variance {
    #[default]
    Population,
    Sample,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Output {
    /// The output's name in the result (and `@name` for later filters).
    pub name: String,
    /// The aggregate: `count`, `signal`, `distinct`, `min`, `max`, `last`, `sum`, `boundedSum`,
    /// `mean`, `stddev`, `zscore`, `text`, `rows`, `values`, `lastRow`, `rowNumbers`.
    pub op: Aggregate,
    /// The column the aggregate reads (all but `count`, `signal`, `rows`,
    /// `lastRow`, `rowNumbers`).
    #[serde(default)]
    pub column: Option<String>,
    /// A number result is clamped into `[lo, hi]` (needed by `boundedSum`).
    #[serde(default)]
    pub bounds: Option<[f64; 2]>,
    /// `stddev` and `zscore`: `population` (the default) or `sample`.
    #[serde(default)]
    pub variance: Variance,
    /// The field of `from` whose z-score `zscore` gives.
    #[serde(default)]
    pub field: Option<String>,
    /// `text`: what joins the values (default `,`).
    #[serde(default = "comma")]
    pub separator: String,
    /// The value when no row passed (`min`, `max`, `last`, `mean`,
    /// `stddev`, `zscore`, `lastRow`); else null.
    #[serde(default)]
    pub default: Option<Value>,
    /// The value when no row passed, for every aggregate.
    #[serde(default)]
    pub on_empty: Option<OnEmpty>,
    /// `onEmpty: keep`: the field of `from` holding the value before the
    /// step, which a later filter's `@name` then reads.
    #[serde(default)]
    pub previous: Option<String>,
    /// The type the value is stored as (after `round`, then `clamp`).
    #[serde(default, rename = "type")]
    pub kind: Option<OutType>,
    /// How a number is rounded before it is stored in `type`: `truncate` (the default for `int`),
    /// `round` (half away from zero), `floor` or `none`.
    #[serde(default)]
    pub round: Option<Round>,
    /// `[min, max]`: the stored value is moved into this range (needs `type`).
    #[serde(default)]
    pub clamp: Option<[f64; 2]>,
}

/// The value of an output when no row passed.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum OnEmpty {
    /// Not written: the value is no key of the record.
    Keep,
    False,
    Zero,
    /// The output's `default`.
    Default,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum OutType {
    Int,
    Float,
    Bool,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Round {
    /// Toward zero.
    Truncate,
    /// Half away from zero.
    #[serde(rename = "round")]
    Nearest,
    Floor,
    None,
}

fn comma() -> String {
    ",".into()
}
