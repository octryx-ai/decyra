//! Rule bases and their operators, and the remaining switches of the
//! variables, as a bundle declares them.

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum And {
    #[default]
    Min,
    Product,
    /// Łukasiewicz: `max(0, a + b - 1)`.
    Bounded,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Or {
    #[default]
    Max,
    ProbabilisticSum,
    /// Łukasiewicz: `min(1, a + b)`.
    Bounded,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Implication {
    #[default]
    Min,
    Product,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Aggregation {
    #[default]
    Max,
    Sum,
}

/// How a rule's weight meets its strength.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Weighting {
    #[default]
    Product,
    Min,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuleBase {
    /// The rule base's name (in `fired` and in errors).
    pub name: String,
    /// How the conditions of a rule combine: `min` (the default), `product`
    /// or `bounded` (`max(0, a + b - 1)`).
    #[serde(default)]
    pub and: And,
    /// How `OR` combines: `max` (the default), `probabilisticSum` (`a + b - ab`) or `bounded`
    /// (`min(1, a + b)`).
    #[serde(default)]
    pub or: Or,
    /// How a rule's strength shapes its output term on the grid: `min` (cut, the default) or
    /// `product` (scale); grid methods only.
    #[serde(default)]
    pub implication: Implication,
    /// How the rules of the base combine per output term: `max` (the default) or `sum`.
    #[serde(default)]
    pub aggregation: Aggregation,
    /// A written weight is divided by this (10: `WITH 8` is 0.8).
    #[serde(default = "super::one")]
    pub weight_scale: f64,
    /// How a weight meets the rule's strength: `product` (`a · w`, the default) or `min` (`min(a,
    /// w)`).
    #[serde(default)]
    pub weighting: Weighting,
    /// Rules as text (`IF … THEN out IS term [WITH w]`) or as data.
    #[serde(default)]
    pub rules: Vec<RuleDef>,
    /// Rules as rows of term names, for large rule bases.
    #[serde(default)]
    pub tables: Vec<RuleTable>,
}

/// A rule: text, or its conditions and consequents as data.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RuleDef {
    Text(String),
    Data(RuleData),
}

/// A rule as data, a conjunction: `if` input → term (`!t` IS NOT t) or a
/// list of terms (all hold), none: always; `then` output → term, a list of
/// terms, or `[term, weight]` (pairs in a list for several terms); `with`
/// the weight of the consequents without their own.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleData {
    /// Per input a term (`!t` for `IS NOT t`) or a list of terms that all hold; without `if` the
    /// rule always fires.
    #[serde(rename = "if", default)]
    pub when: serde_json::Map<String, Value>,
    /// Per output a term, `[term, weight]`, or a list of them.
    pub then: serde_json::Map<String, Value>,
    /// The weight of the outputs that have none of their own (else the full weight).
    #[serde(default)]
    pub with: Option<f64>,
}

/// Rows of term names, one column per input (`*` any, `!t` IS NOT t), then
/// one term per output (`*` none) and no weight, one, or one per output.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuleTable {
    /// The inputs, one cell each per row.
    pub columns: Vec<String>,
    /// The output (or list of outputs) each row sets: one term per output after the cells.
    pub then: super::super::table::Then,
    /// One rule per row: a cell per column (`*` or empty: any, `!t`: IS NOT t), a term per output
    /// (`*`: not set), then no weight, one for all outputs, or one per output.
    pub rows: Vec<Vec<Value>>,
}

/// What a category input that is no category (an unknown name, a number
/// that is no position) counts as.
#[derive(Deserialize, schemars::JsonSchema, Default)]
#[serde(rename_all = "camelCase")]
pub enum Unknown {
    /// Missing: every term has degree 0.
    #[default]
    Missing,
    /// This category (a name or a position).
    Default(Value),
}

/// Data per term of a `list` output, emitted with each listed term.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ListData {
    /// The data columns: each a name, or a column as a table layout writes it (`{name: kind,
    /// type: category, categories: [a, b]}`, `{name: weight, type: int, min: 0, max: 255}`), whose
    /// type a block entry's `rows` then takes.
    pub columns: Vec<super::ListColumn>,
    /// By term position (a list) or term name (an object); a row is a list
    /// (by column position) or an object (by column name).
    pub rows: Value,
}

impl ListData {
    /// The column names, in order.
    pub fn names(&self) -> Vec<String> {
        self.columns.iter().map(|c| c.name().to_owned()).collect()
    }
}
