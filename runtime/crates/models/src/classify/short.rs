//! The short forms of a classify model's rows, lowered into today's
//! entries before anything else reads the model:
//!
//! - `entries` (a classifier's or a table's) as a map class name → value
//!   or list of values, in the written order: one row `{to, values}` each;
//! - `lookup:` a map source value → class name, one row per key in the
//!   written order; as a table key, or as an item `- lookup: {…}` inside an
//!   `entries` list (its rows go there);
//! - a table that is only such a map (no table key at all) is its entries.
//!
//! A value written as a number is its text (`4` → `"4"`); `[]` is the row
//! for the empty or missing value (as `values: []`).

use serde_json::{Map, Value, json};

/// The keys that make a table map a table with settings (else it is a map
/// of entries).
const TABLE_KEYS: [&str; 11] = [
    "entries",
    "lookup",
    "rowDefaults",
    "target",
    "categories",
    "precedence",
    "overlap",
    "numericRanges",
    "default",
    "numberText",
    "nonNumber",
];

/// Every classifier's and table's rows in today's form.
pub fn lower(model: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(Value::Object(tables)) = model.get_mut("tables") {
        for (name, table) in tables.iter_mut() {
            *table = lower_table(table.take()).map_err(|e| format!("table '{name}': {e}"))?;
        }
    }
    if let Some(Value::Array(classifiers)) = model.get_mut("classifiers") {
        for c in classifiers.iter_mut().filter_map(Value::as_object_mut) {
            let at = c
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if let Some(entries) = c.remove("entries") {
                let rows = rows(entries).map_err(|e| format!("classifier '{at}': {e}"))?;
                c.insert("entries".into(), Value::Array(rows));
            }
        }
    }
    Ok(())
}

/// A table in today's form: a list of entries, or `{entries, …settings}`.
fn lower_table(table: Value) -> Result<Value, String> {
    let Value::Object(mut map) = table else {
        return match table {
            Value::Array(_) => Ok(Value::Array(rows(table)?)),
            other => Ok(other),
        };
    };
    if !map.keys().any(|k| TABLE_KEYS.contains(&k.as_str())) {
        return Ok(Value::Array(rows(Value::Object(map))?));
    }
    let mut all = match map.remove("entries") {
        Some(entries) => rows(entries)?,
        None => Vec::new(),
    };
    if let Some(lookup) = map.remove("lookup") {
        all.extend(lookup_rows(lookup)?);
    }
    map.insert("entries".into(), Value::Array(all));
    Ok(Value::Object(map))
}

/// Rows of an `entries` value: a list (items `{lookup: …}` spliced in) or
/// a map class → value(s).
fn rows(entries: Value) -> Result<Vec<Value>, String> {
    match entries {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Object(mut one) if one.len() == 1 && one.contains_key("lookup") => {
                        out.extend(lookup_rows(one.remove("lookup").unwrap_or_default())?);
                    }
                    other => out.push(other),
                }
            }
            Ok(out)
        }
        Value::Object(map) => (map.into_iter())
            .map(|(to, values)| Ok(json!({"to": to, "values": texts(values)?})))
            .collect(),
        other => Err(format!(
            "`entries` is a list or a map class → values, not {other}"
        )),
    }
}

/// `lookup`: a map source value → class name, one row per key.
fn lookup_rows(lookup: Value) -> Result<Vec<Value>, String> {
    let Value::Object(map) = lookup else {
        return Err(format!(
            "`lookup` is a map source value → class name, not {lookup}"
        ));
    };
    (map.into_iter())
        .map(|(value, to)| match to {
            Value::String(to) => Ok(json!({"to": to, "values": [value]})),
            other => Err(format!(
                "lookup '{value}': the class is a name, not {other}"
            )),
        })
        .collect()
}

/// A value or list of values as texts (a number is its text).
fn texts(values: Value) -> Result<Vec<Value>, String> {
    let one = |v: Value| match v {
        Value::String(_) => Ok(v),
        Value::Number(n) => Ok(Value::String(n.to_string())),
        Value::Bool(b) => Ok(Value::String(b.to_string())),
        other => Err(format!("a source value is a text or a number, not {other}")),
    };
    match values {
        Value::Array(list) => list.into_iter().map(one).collect(),
        Value::Null => Ok(Vec::new()),
        single => Ok(vec![one(single)?]),
    }
}
