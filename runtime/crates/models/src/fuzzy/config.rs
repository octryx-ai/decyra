//! The fuzzy model as a bundle declares it (JSON or YAML, a literal or a
//! table reference), read strictly: an unknown field fails the load.

use serde::Deserialize;
use serde_json::Value;

mod forms;
mod rules;

pub use forms::{ListColumn, NamedForm, NumberType, TermsForm};
pub use rules::{
    Aggregation, And, Implication, ListData, Or, RuleBase, RuleData, RuleDef, RuleTable, Unknown,
    Weighting,
};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Model {
    /// The input variables (record fields or other rule bases' outputs); a list or a map by name.
    #[serde(deserialize_with = "forms::named")]
    #[schemars(with = "NamedForm<InputVar>")]
    pub inputs: Vec<InputVar>,
    /// The output variables (a number, term degrees or listed terms); a list or a map by name.
    #[serde(deserialize_with = "forms::named")]
    #[schemars(with = "NamedForm<OutputVar>")]
    pub outputs: Vec<OutputVar>,
    /// The rule bases, in order; a later base may read an earlier base's output as an input.
    pub rule_bases: Vec<RuleBase>,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OutOfRange {
    /// The value is moved to the nearest end of the range.
    #[default]
    Clamp,
    /// The value counts as missing: every term has degree 0.
    Null,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Rounding {
    None,
    /// Half away from zero.
    Round,
    /// Half to even (banker's rounding).
    HalfEven,
    Floor,
    /// Toward zero.
    Truncate,
}

/// The input range mapped linearly onto integer codes before the terms
/// are evaluated (their parameters are then codes).
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Quantize {
    /// The integer codes the two ends of `range` map to: `[c0, c1]`.
    pub codes: [f64; 2],
    /// How the mapped value is rounded: `round` (the default), `halfEven`, `floor` or `none`.
    #[serde(default = "round")]
    pub rounding: Rounding,
}

fn round() -> Rounding {
    Rounding::Round
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InputVar {
    /// The variable's name in the rules.
    pub name: String,
    /// The name read from the step's records (default: `name`).
    #[serde(default)]
    pub field: Option<String>,
    /// An output of another rule base: its crisp value, or a `degrees` output's degrees and terms.
    #[serde(default)]
    pub output: Option<String>,
    /// The value range `[min, max]`; a value outside it is handled by `outOfRange`.
    #[serde(default)]
    pub range: Option<[f64; 2]>,
    /// A value outside `range`: `clamp` (the default) moves it to the nearest end, `null` counts it
    /// as missing (every term 0).
    #[serde(default)]
    pub out_of_range: OutOfRange,
    /// Maps the (clamped) value linearly from `range` onto integer codes and rounds it before the
    /// terms are evaluated; the term parameters are then codes. Needs `range`.
    #[serde(default)]
    pub quantize: Option<Quantize>,
    /// The input is a category: its name (or index) in this list.
    #[serde(default)]
    pub categories: Option<Vec<String>>,
    /// With `categories`: what an unknown category counts as.
    #[serde(default)]
    pub unknown: Unknown,
    /// The terms: each a name and one membership function; a list, or a map from name to its short
    /// form (`x > 250`, `not low`, `[high, veryHigh]`, `{85: 0, 95: 1}`, today's keys).
    #[serde(default, deserialize_with = "forms::terms")]
    #[schemars(with = "TermsForm")]
    pub terms: Vec<Term>,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Defuzzify {
    #[default]
    Centroid,
    WeightedAverage,
    MeanOfMax,
    Max,
    /// No defuzzification: the degree of every output term.
    Degrees,
    /// As `degrees`, given as a list of the terms at or above `threshold`.
    List,
}

impl Defuzzify {
    /// Term degrees rather than one number (`degrees`, `list`).
    pub fn is_degrees(self) -> bool {
        matches!(self, Self::Degrees | Self::List)
    }
}

/// The order of a `list` output.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum ListOrder {
    /// By the term's position in the variable.
    #[default]
    Index,
    /// Highest degree first, then by position.
    Degree,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Combine {
    #[default]
    Max,
    /// `min(1, a + b)`.
    SumClamped,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OutputVar {
    /// The output's name in the rules and in the result.
    pub name: String,
    /// The range `[min, max]` the grid methods (`centroid`, `meanOfMax`, `max`) discretise.
    #[serde(default)]
    pub range: Option<[f64; 2]>,
    /// The terms, each with a membership function; for `degrees` and `list` only their names
    /// (`[a, b]` is short for `[{name: a}, {name: b}]`). A `list` output whose `data.rows` is an
    /// object by term name may leave them out: the terms are its keys, in order.
    #[serde(default, deserialize_with = "forms::terms")]
    #[schemars(with = "TermsForm")]
    pub terms: Vec<Term>,
    /// The type the value is stored as, after `scale` and `rounding`: `int` (truncated when there is
    /// no `rounding`) or `float`; for a crisp value, every degree and a listed term's degree.
    #[serde(default, rename = "type")]
    pub kind: Option<NumberType>,
    /// `[min, max]`: the stored value is moved into this range (after `type`).
    #[serde(default)]
    pub clamp: Option<[f64; 2]>,
    /// How the activated terms become the result: `centroid` (the default), `weightedAverage`,
    /// `meanOfMax`, `max`, `degrees` (every term's degree) or `list` (the terms at or above
    /// `threshold`).
    #[serde(default)]
    pub defuzzify: Defuzzify,
    /// Points of the discretised range for the grid methods.
    #[serde(default = "resolution")]
    pub resolution: usize,
    /// The value when no rule fires (else the output is missing).
    #[serde(default)]
    pub default: Option<f64>,
    /// `degrees`: the factor on every degree, then `rounding`.
    #[serde(default = "one")]
    pub scale: f64,
    /// How the value (a degree after `scale`) is rounded: `none` (the default), `round`,
    /// `halfEven`, `floor` or `truncate`.
    #[serde(default = "none")]
    pub rounding: Rounding,
    /// `degrees`: how the rule bases that set the output combine.
    #[serde(default)]
    pub combine: Combine,
    /// `list`: the lowest degree (after `scale`, `rounding`) listed; a
    /// degree of 0 is never listed.
    #[serde(default)]
    pub threshold: f64,
    /// `list`: `index` (by the term's position, the default) or `degree` (highest first).
    #[serde(default)]
    pub order: ListOrder,
    /// `list`: data per term, emitted with each listed term.
    #[serde(default)]
    pub data: Option<ListData>,
    /// `list`: also give every term's degree (as a `degrees` output would)
    /// under this name, so a caller needs no second output to read them.
    #[serde(default)]
    pub degrees_as: Option<String>,
}

fn resolution() -> usize {
    101
}

fn one() -> f64 {
    1.0
}

fn none() -> Rounding {
    Rounding::None
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Continuity {
    /// On a vertical step the later point counts.
    #[default]
    Right,
    Left,
}

/// A term: its name and exactly one membership function (none for the
/// terms of a `degrees` output).
#[derive(Deserialize, schemars::JsonSchema, Default, Clone)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Term {
    /// The term's name in the rules.
    pub name: String,
    /// `[a, b, c]`: rises from a to b, falls to c.
    #[serde(default)]
    pub triangle: Option<[f64; 3]>,
    /// `[a, b, c, d]`: rises from a to b, 1 from b to c, falls to d.
    #[serde(default)]
    pub trapezoid: Option<[f64; 4]>,
    /// `x`: 1 exactly at x, else 0.
    #[serde(default)]
    pub singleton: Option<f64>,
    /// `[a, b]`: 1 up to a, falls to 0 at b.
    #[serde(default)]
    pub shoulder_left: Option<[f64; 2]>,
    /// `[a, b]`: 0 up to a, rises to 1 at b.
    #[serde(default)]
    pub shoulder_right: Option<[f64; 2]>,
    /// `[a, b]`: 0 at a, 1 at b, a line between, outside the ends (a > b: falls).
    #[serde(default)]
    pub ramp: Option<[f64; 2]>,
    /// `[mean, sigma]`: `exp(-(x - mean)² / (2 sigma²))`.
    #[serde(default)]
    pub gaussian: Option<[f64; 2]>,
    /// `[[x, y], …]` or `{x: y, …}` (rising x): a line through the points, outside them the ends.
    #[serde(default, deserialize_with = "forms::points")]
    #[schemars(with = "Option<forms::PointsForm>")]
    pub points: Option<Vec<[f64; 2]>>,
    /// With `points` and a vertical step (two points at one x): `right` (the later counts) or `left`.
    #[serde(default)]
    pub continuity: Option<Continuity>,
    /// Crisp: 1 when the value equals this, else 0.
    #[serde(default)]
    pub eq: Option<f64>,
    /// Crisp: 1 when the value is at least this, else 0.
    #[serde(default)]
    pub ge: Option<f64>,
    /// Crisp: 1 when the value is above this, else 0.
    #[serde(default)]
    pub gt: Option<f64>,
    /// Crisp: 1 when the value is at most this, else 0.
    #[serde(default)]
    pub le: Option<f64>,
    /// Crisp: 1 when the value is below this, else 0.
    #[serde(default)]
    pub lt: Option<f64>,
    /// Categories (names or indices) the term matches.
    #[serde(default)]
    pub one_of: Option<Vec<Value>>,
    /// `1 - μ` of an earlier term of the same variable.
    #[serde(default)]
    pub not: Option<String>,
    /// Max / min of earlier terms of the same variable.
    #[serde(default)]
    pub any_of: Option<Vec<String>>,
    /// The minimum of earlier terms of the same variable (all must hold).
    #[serde(default)]
    pub all_of: Option<Vec<String>>,
    /// The input value is the degree (clamped to [0, 1]).
    #[serde(default)]
    pub direct: Option<bool>,
}

impl Term {
    /// A term with only a name (of a `degrees` or `list` output).
    pub fn named(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
}
