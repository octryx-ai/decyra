//! The step's configuration: one `formula`, or a formula `set` with its
//! options, and the expansion of `each` templates, `if` groups and scopes at
//! load (`groups.rs`).

mod cases;
mod groups;
mod named;
mod rows_of;

pub use groups::Expanded;
pub use rows_of::{RowsColumn, RowsOf};

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::mode::{Compare, Divide, Numbers};
use crate::set::Entry;
use crate::typed::TypeDef;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FormulaConfig {
    /// One formula; the step's value is its value, e.g.
    /// `ROUND(event.amount * 1.1, 2)`.
    #[serde(default)]
    pub formula: Option<String>,
    /// The unit this step belongs to, when it is a closed unit's step: it then
    /// compiles against that unit's own functions (shadowing project ones) as
    /// well as the project libraries. Set by the compiler, not by hand; it is
    /// part of the schema so the processor's block contract accepts it.
    #[serde(default)]
    pub unit: Option<String>,
    /// A formula set: a map of output → formula (each runs after the
    /// outputs it reads), or a list of one-entry maps run in order (a name
    /// may be assigned again; `stopIf: <condition>` ends the set; `each:`
    /// repeats a template). The step's value is a record of the outputs.
    #[serde(default)]
    pub set: Option<SetDef>,
    /// The names that form the record (default: every name of the set).
    #[serde(default)]
    pub outputs: Option<Vec<String>>,
    /// Names of the set that are only helpers: every other name forms the
    /// record (instead of listing `outputs`).
    #[serde(default)]
    pub local: Vec<String>,
    /// The set's record keeps a name whose value is blank (as null) instead
    /// of leaving it out; a merge with `nullRemoves` then removes the field.
    #[serde(default)]
    pub keep_blank: bool,
    /// Declared types of names; a value is stored in its type on every
    /// assignment, and an unassigned name has the type's default. Also
    /// `float: [a, b]` and groups `{type, …, names: [a, b]}`.
    #[serde(default, deserialize_with = "crate::typed::types")]
    #[schemars(with = "BTreeMap<String, crate::typed::Declared>")]
    pub types: BTreeMap<String, TypeDef>,
    /// Types for names the set assigns, reads or outputs but does not
    /// declare (a type catalogue's); other names stay out.
    #[serde(default, deserialize_with = "crate::typed::types")]
    #[schemars(with = "BTreeMap<String, crate::typed::Declared>")]
    pub available_types: BTreeMap<String, TypeDef>,
    /// Bundle files with type catalogues (as `availableTypes`), in order:
    /// the first that types a name gives its type.
    #[serde(default)]
    pub type_catalogs: Vec<String>,
    /// `strict` (default) or `nan`: blank in arithmetic is NaN, NaN and
    /// ±inf are values.
    #[serde(default)]
    pub numbers: Numbers,
    /// `strict` (default) or `loose`: `loose_eq` / `loose_lt`, booleans 1
    /// and 0, values read as numbers and truth values.
    #[serde(default)]
    pub compare: Compare,
    /// `error`, `nan` or `zero`: the value of `x / 0` (default: `nan` with
    /// `numbers: nan`, else `error`).
    #[serde(default)]
    pub divide_by_zero: Option<Divide>,
    /// Nesting depth of one Rhai expression the translation may reach,
    /// 2 to 256, as `maxExprDepth` of `kind: Script`: raises the limit of
    /// deeply nested formulas for this step (never lowers the revision's).
    #[serde(default)]
    pub max_expr_depth: Option<usize>,
    /// Steps the formulas read under another name, name → step:
    /// `{request_in: card_in}` reads `card_in.amount` for
    /// `request_in.amount`, so one set serves several steps. Fields, lists
    /// and the set's own names are never renamed.
    #[serde(default)]
    pub bind: BTreeMap<String, String>,
    /// Names of `bind` that may stay unread (the authoring form's own
    /// `stream` bind); any other bound name nothing reads is an error.
    #[serde(default, rename = "bindOptional")]
    pub bind_optional: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum SetDef {
    /// Output → formula; the key `each` holds templates.
    Map(BTreeMap<String, Item>),
    /// `- name: formula`, `- stopIf: condition`, `- each: {…}`,
    /// `- if: condition` with `then: […]` (and `else: […]`),
    /// `- scope: {name, types, local, set}`, `- exitIf: condition`,
    /// `- block: name` (with `with`, `into`, `as`): a block of the bundle
    /// bound to the set's names.
    List(#[serde(deserialize_with = "named::entries")] Vec<BTreeMap<String, Item>>),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Item {
    Cases(cases::Cases),
    Formula(String),
    /// A constant number (`- limit: 10`).
    Number(serde_json::Number),
    /// A constant boolean (`- flag: true`).
    Bool(bool),
    Each(Each),
    Scope(Scope),
    Loop(Loop),
    Templates(Vec<Each>),
    /// The entries of `then` or `else`.
    Entries(#[serde(deserialize_with = "named::entries")] Vec<BTreeMap<String, Item>>),
    /// `with`, `into` and `row` of a `block` entry: a name → a formula or
    /// a name.
    Names(BTreeMap<String, String>),
    /// `spread` of a `block` entry: results.
    Results(Vec<String>),
    /// `rows` of a `block` entry: a name → the rows of a list result.
    Rows(BTreeMap<String, RowsOf>),
}

/// A loop over a list-form set's entries (`groups::loops`): `times` passes,
/// the rows of a matrix or list (`rows`, a row `as` a name, default `row`)
/// or the items of a list (`over`, each `as` a name).
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Loop {
    #[serde(default)]
    pub times: Option<String>,
    #[serde(default)]
    pub rows: Option<String>,
    #[serde(default)]
    pub over: Option<String>,
    #[serde(default, rename = "as")]
    pub name: Option<String>,
    /// A name that holds the pass number (from 1).
    #[serde(default)]
    pub index: Option<String>,
    #[serde(deserialize_with = "named::entries")]
    pub set: Vec<BTreeMap<String, Item>>,
}

/// Entries with names of their own: `x` assigned in scope `u15` is `x_u15`
/// in the set, so a unit of a large set writes its names as they are.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    /// The suffix of its local names: letters, digits, `_`.
    pub name: String,
    /// Typed local names (the same forms as the set's `types`).
    #[serde(default, deserialize_with = "crate::typed::types")]
    #[schemars(with = "BTreeMap<String, crate::typed::Declared>")]
    pub types: BTreeMap<String, TypeDef>,
    /// Untyped local names; `auto` (alone or in the list): also every name
    /// the scope assigns that nothing outside it mentions (`groups::auto`).
    #[serde(default, deserialize_with = "groups::auto::written")]
    #[schemars(with = "Value")]
    pub local: Vec<String>,
    /// Names of the set the scope reads and writes under another name:
    /// `{rules: M_RulesEx}` reads `M_RulesEx` where the scope says `rules`,
    /// so units that differ only in such names share their entries.
    #[serde(default)]
    pub bind: BTreeMap<String, String>,
    /// Its entries, in order; `exitIf: condition` skips the rest of them.
    #[serde(deserialize_with = "named::entries")]
    pub set: Vec<BTreeMap<String, Item>>,
}

/// A template repeated for each row, expanded at load: `{kind}` (or
/// `{kind.field}` for a record row) in names and formulas becomes the row's
/// value.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Each {
    #[serde(rename = "for")]
    pub var: String,
    /// The rows: a list, a map (one row `{key, value}` per entry), or a
    /// JSON or YAML file of the bundle with a pointer to either,
    /// `kinds.json#/kinds`.
    #[serde(rename = "in")]
    pub rows: Rows,
    pub set: Box<SetDef>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Rows {
    List(Vec<Value>),
    File(String),
    /// A map: one row per entry, `{var.key}` and `{var.value}`.
    Map(serde_json::Map<String, Value>),
}

/// The entries of a map as rows `{key, value}`.
pub fn map_rows(map: &serde_json::Map<String, Value>) -> Vec<Value> {
    (map.iter())
        .map(|(key, value)| serde_json::json!({"key": key, "value": value}))
        .collect()
}

/// Reads a bundle file by path.
pub type Files<'a> = &'a dyn Fn(&str) -> Result<String, String>;

/// What the blocks of the bundle read and give, for `block` entries.
#[derive(Clone, Copy)]
pub enum Blocks<'a> {
    Known(&'a decyra_values::ports::BlockPorts<'a>),
    /// No bundle around (a formula evaluated on its own): an error.
    Unknown,
    /// For an analysis of the written entries only: a `block` entry gives
    /// none (the names it assigns are not known).
    Skip,
}

/// The entries of a set, templates and groups expanded.
pub fn entries(set: &SetDef, files: Files<'_>, blocks: Blocks<'_>) -> Result<Expanded, String> {
    entries_with(set, (files, blocks), &[])
}

/// As `entries`, with the names a scope's `local: auto` leaves to the set
/// (`program::kept`).
pub fn entries_with(
    set: &SetDef,
    (files, blocks): (Files<'_>, Blocks<'_>),
    outputs: &[String],
) -> Result<Expanded, String> {
    let out = groups::expand(set, files, blocks, outputs)?;
    if !out.ordered {
        let mut seen = std::collections::BTreeSet::new();
        for entry in &out.entries {
            if let Entry::Assign { name, .. } = entry
                && !seen.insert(name.clone())
            {
                return Err(format!("formula set: '{name}' is assigned twice"));
            }
        }
    }
    Ok(out)
}

/// Placeholders of the templates around, innermost last.
type Bindings = [(String, Value)];

/// The rows at `file.json#/pointer` (or a YAML file, by its extension): a
/// list, or the entries of a map.
fn rows_of(reference: &str, files: Files<'_>) -> Result<Vec<Value>, String> {
    let (path, pointer) = reference.split_once('#').unwrap_or((reference, ""));
    let text = files(path)?;
    let doc =
        decyra_model::data_file::parse(path, &text).map_err(|e| format!("each: '{path}': {e}"))?;
    match doc.pointer(pointer) {
        Some(Value::Array(rows)) => Ok(rows.clone()),
        Some(Value::Object(map)) => Ok(map_rows(map)),
        _ => Err(format!("each: '{reference}' is no list and no map")),
    }
}

/// `text` with `{var}` and `{var.field}` replaced by the rows' values.
fn fill(text: &str, bound: &Bindings) -> Result<String, String> {
    let mut out = text.to_owned();
    for (var, row) in bound.iter().rev() {
        if let Value::Object(fields) = row {
            for (field, value) in fields {
                out = out.replace(&format!("{{{var}.{field}}}"), &scalar(value));
            }
        } else {
            out = out.replace(&format!("{{{var}}}"), &scalar(row));
        }
        if out.contains(&format!("{{{var}")) {
            return Err(format!(
                "each: '{text}' names a value '{var}' does not have"
            ));
        }
    }
    Ok(out)
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
