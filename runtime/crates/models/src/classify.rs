//! Block `classify`: category tables from the bundle map an input value
//! to a target — exact values, wildcards (`*`, `?`), inclusive numeric
//! ranges — with a chosen precedence and a default
//! (`docs/concepts/classify.md`).
//!
//! Each table (a literal or a table reference) is compiled once per
//! content: exact values into hash maps, ranges into disjoint sorted
//! pieces (one binary search), wildcards into an ordered list of plain
//! prefix / suffix / substring tests or a small matcher. One step holds
//! several classifiers; its value is a record with one value each.

mod config;
mod detail;
mod glob;
mod named;
mod ranges;
mod short;
mod table;
#[cfg(test)]
mod tests;
mod view;
mod wild;

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::Value;

use crate::Fallible;
use crate::forms;
use crate::read::Names;
use crate::record::Record;

pub use config::Wildcards;
use config::{Model, Target};
pub use glob::Pattern;
use table::Table;
pub use table::{lowercase, lowercase_into};
pub use view::view;

/// The classifiers of one variant.
pub struct Classifiers {
    tables: Vec<Table>,
    names: Names,
    record: Record,
    /// Per classifier the earlier classifier whose result it reads
    /// (`field` naming it), else none: it reads its field.
    chain: Vec<Option<usize>>,
}

/// (field read, name given) of each classifier of a model; a classifier
/// whose `field` names an earlier one reads no field (`None`), but gives
/// its value like every other.
pub fn fields(model: &Value) -> Fallible<Vec<(Option<String>, String)>> {
    let classifiers = read(model)?.classifiers;
    let mut out = Vec::new();
    for (i, c) in classifiers.iter().enumerate() {
        let field = c.field.clone().unwrap_or_else(|| c.name.clone());
        let chained = classifiers[..i].iter().any(|e| e.name == field);
        out.push(((!chained).then_some(field), c.name.clone()));
    }
    Ok(out)
}

/// The type each classifier's result has, as a set declares one: a name
/// among `categories` (when its `default` is one of them or none) a
/// category, an index an int, a number a float; a free name none.
pub fn result_types(model: &Value) -> Fallible<Vec<(String, Option<Value>)>> {
    Ok((read(model)?.classifiers.into_iter())
        .map(|c| {
            let ty = match (c.target, &c.categories) {
                (Target::Index, _) => Some(serde_json::json!({"type": "int"})),
                (Target::Number, _) => Some(serde_json::json!({"type": "float"})),
                (Target::Name, Some(categories)) => match &c.default {
                    None => Some(serde_json::json!({"type": "category", "categories": categories})),
                    Some(Value::String(d)) if categories.contains(d) => {
                        Some(serde_json::json!({"type": "category", "categories": categories, "default": d}))
                    }
                    Some(_) => None,
                },
                (Target::Name, None) => None,
            };
            (c.name, ty)
        })
        .collect())
}

/// Per classifier the earlier classifier its `field` names; a `field`
/// naming a later one is an error.
fn chain(classifiers: &[config::Classifier]) -> Fallible<Vec<Option<usize>>> {
    let at = |name: &str| classifiers.iter().position(|c| c.name == name);
    (classifiers.iter().enumerate())
        .map(|(i, c)| match c.field.as_deref().and_then(at) {
            Some(j) if j < i => Ok(Some(j)),
            Some(j) if j > i => Err(format!(
                "classifier '{}': `field: {}` names a later classifier; a classifier reads only the results of earlier ones",
                c.name, classifiers[j].name
            )),
            _ => Ok(None),
        })
        .collect()
}

/// The model as written: `defaults` filled in, one-text `values` as lists.
fn read(model: &Value) -> Fallible<Model> {
    let mut object = model
        .as_object()
        .ok_or("the model is not an object")?
        .clone();
    let defaults = crate::defaults::take(&mut object)?;
    short::lower(&mut object)?;
    named::resolve(&mut object, &defaults)?;
    crate::defaults::fill(&mut object, "classifiers", &defaults);
    one_value_entries(&mut object);
    decyra_values::typed::parse(Value::Object(object))
}

impl Classifiers {
    /// The classifiers of a model, checked strictly.
    pub fn parse(model: &Value) -> Fallible<Self> {
        let model = read(model)?;
        let mut names: Vec<&str> = Vec::new();
        let mut tables = Vec::new();
        for c in &model.classifiers {
            let at = |e: String| format!("classifier '{}': {e}", c.name);
            if c.name.is_empty() || names.contains(&c.name.as_str()) {
                return Err(format!(
                    "classifier '{}': the name is empty or not unique",
                    c.name
                ));
            }
            if c.target == Target::Index && c.categories.is_none() {
                return Err(at("`target: index` needs `categories`".into()));
            }
            names.push(&c.name);
            tables.push(Table::new(c).map_err(at)?);
        }
        let chain = chain(&model.classifiers)?;
        let fields: Vec<Option<String>> = (model.classifiers.iter().zip(&chain))
            .map(|(c, earlier)| {
                earlier
                    .is_none()
                    .then(|| c.field.clone().unwrap_or_else(|| c.name.clone()))
            })
            .collect();
        Ok(Self {
            tables,
            names: Names::new(&fields),
            record: Record::new(names.into_iter()),
            chain,
        })
    }

    /// One value per classifier for the input values (`None`: missing).
    /// A classifier whose `field` names an earlier one reads its result.
    pub fn evaluate(&self, inputs: &[Option<Dynamic>]) -> Vec<Dynamic> {
        let (mut text, mut lower) = (String::new(), String::new());
        let mut out: Vec<Dynamic> = Vec::with_capacity(self.tables.len());
        for (i, (table, input)) in self.tables.iter().zip(inputs).enumerate() {
            let input = match self.chain.get(i).copied().flatten() {
                Some(j) => Some(out[j].clone()).filter(|v| !v.is_unit()),
                None => input.clone(),
            };
            forms::text_as(input.as_ref(), table.number_text, &mut text);
            lower.clear();
            if table.needs_lower() {
                lowercase_into(&text, &mut lower);
            }
            let number = forms::number_as(input.as_ref(), table.non_number);
            out.push(table.value(&text, &lower, number));
        }
        out
    }

    /// The value as a record from the step's records.
    pub fn record_of(&self, records: &[Dynamic]) -> Fallible<Dynamic> {
        let inputs = self.names.values(records)?;
        Ok(self.record.of(self.evaluate(&inputs).into_iter()))
    }
}

/// An entry's `values` written as one text (a table cell): that value, or
/// none when the text is empty.
fn one_value_entries(model: &mut serde_json::Map<String, Value>) {
    let classifiers = model.get_mut("classifiers").and_then(Value::as_array_mut);
    for c in classifiers.into_iter().flatten() {
        let entries = c.get_mut("entries").and_then(Value::as_array_mut);
        for entry in entries.into_iter().flatten() {
            if let Some(v) = entry.get_mut("values")
                && let Value::String(text) = v
            {
                *v = if text.is_empty() {
                    Value::Array(Vec::new())
                } else {
                    Value::Array(vec![Value::String(std::mem::take(text))])
                };
            }
        }
    }
}

/// The JSON schema of the model as written (for the reference page).
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(config::Model)).unwrap_or_default()
}
