//! The `types` of a set as written: one name with its type
//! (`score: {type: int, max: 255}`), several names of one plain type
//! (`float: [a, b, c]`), or a group of names sharing one type
//! (`counters: {type: int, min: 0, max: 65535, names: [a, b]}`, the key is
//! only a label). Names may come from a list as `each` writes it: in a
//! list `{for: x, in: [a, b], names: ["{x}_n"]}`, in a group `for`, `in`
//! beside `names`. Expanded at load into one type per name.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::TypeDef;

/// The plain types a name list may be declared as.
const PLAIN: [&str; 4] = ["int", "float", "text", "bool"];

/// The schema of one entry (read by `types`, which keeps the error of a
/// type definition instead of an untagged "no variant matched").
#[derive(schemars::JsonSchema)]
pub enum Declared {
    /// `float: [a, b, c]`: the key is the type; an item may be
    /// `{for, in, names}`.
    Names(Vec<Value>),
    /// One name's type, or with `names` a group's.
    Def(Box<TypeDef>),
}

/// `deserialize_with` for a `types` map.
pub fn types<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, TypeDef>, D::Error> {
    let written = BTreeMap::<String, Value>::deserialize(d)?;
    expand(written).map_err(serde::de::Error::custom)
}

fn expand(written: BTreeMap<String, Value>) -> Result<BTreeMap<String, TypeDef>, String> {
    let mut out = BTreeMap::new();
    let mut add = |name: String, def: TypeDef| match out.insert(name.clone(), def) {
        Some(_) => Err(format!("types: '{name}' is declared twice")),
        None => Ok(()),
    };
    for (key, value) in written {
        let declared = match value {
            Value::Array(_) => Declared::Names(
                serde_json::from_value(value)
                    .map_err(|e| format!("types: '{key}': a list of names ({e})"))?,
            ),
            _ => Declared::Def(
                serde_json::from_value(value).map_err(|e| format!("types: '{key}': {e}"))?,
            ),
        };
        match declared {
            Declared::Names(names) => {
                if !PLAIN.contains(&key.as_str()) {
                    return Err(format!(
                        "types: a list of names needs a type as its key \
                         ({}), not '{key}'; a group with settings is \
                         `{key}: {{type: …, names: […]}}`",
                        PLAIN.join(", ")
                    ));
                }
                for item in names {
                    for name in item_names(&key, item)? {
                        add(name, TypeDef::plain(&key))?;
                    }
                }
            }
            Declared::Def(mut def) if !def.names.is_empty() => {
                for name in group_names(&key, &mut def)? {
                    add(name, (*def).clone())?;
                }
            }
            Declared::Def(def) => add(key, *def)?,
        }
    }
    Ok(out)
}

/// The names of one item of a name list: a name, or `{for, in, names}`.
fn item_names(key: &str, item: Value) -> Result<Vec<String>, String> {
    match item {
        Value::String(name) => Ok(vec![name]),
        Value::Object(map)
            if map
                .keys()
                .all(|k| matches!(k.as_str(), "for" | "in" | "names")) =>
        {
            let var = map.get("for").and_then(Value::as_str);
            let names: Option<Vec<String>> = map.get("names").and_then(Value::as_array).map(|n| {
                n.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            });
            match (var, map.get("in"), names) {
                (Some(var), Some(rows), Some(names)) => from_rows(key, var, rows, &names),
                _ => Err(format!(
                    "types: '{key}': an item is a name or `{{for, in, names}}`"
                )),
            }
        }
        _ => Err(format!(
            "types: '{key}': an item is a name or `{{for, in, names}}`"
        )),
    }
}

/// Each template of `names` for each row of `rows` (a list, or a mapping
/// as rows `{key, value}`): `{var}` is the row, `{var.field}` a field.
fn from_rows(key: &str, var: &str, rows: &Value, names: &[String]) -> Result<Vec<String>, String> {
    let rows: Vec<Value> = match rows {
        Value::Array(rows) => rows.clone(),
        Value::Object(map) => (map.iter())
            .map(|(k, v)| serde_json::json!({"key": k, "value": v}))
            .collect(),
        _ => return Err(format!("types: '{key}': `in` is a list or a mapping")),
    };
    let text = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        _ => None,
    };
    let mut out = Vec::new();
    for row in &rows {
        for template in names {
            let mut name = template.clone();
            if let Some(whole) = text(row) {
                name = name.replace(&format!("{{{var}}}"), &whole);
            }
            if let Value::Object(fields) = row {
                for (field, value) in fields {
                    if let Some(v) = text(value) {
                        name = name.replace(&format!("{{{var}.{field}}}"), &v);
                    }
                }
            }
            if name.contains(&format!("{{{var}")) {
                return Err(format!(
                    "types: '{key}': '{template}' has no value for {{{var}…}} in a row"
                ));
            }
            out.push(name);
        }
    }
    Ok(out)
}

/// The names of a group, its templates over `for`/`in` when it has them
/// (taken off the definition).
fn group_names(key: &str, def: &mut TypeDef) -> Result<Vec<String>, String> {
    let written = std::mem::take(&mut def.names);
    match (def.each.take(), def.rows.take()) {
        (None, None) => Ok(written),
        (Some(var), Some(rows)) => from_rows(key, &var, &rows, &written),
        _ => Err(format!("types: '{key}': `for` and `in` go together")),
    }
}

#[cfg(feature = "legacy-rhai")]
impl TypeDef {
    /// What the type stores, as JSON (to show two declarations side by side).
    pub(crate) fn shown(&self) -> Value {
        let mut out = serde_json::json!({"type": self.kind});
        let fields = [
            ("min", self.min.map(Value::from)),
            ("max", self.max.map(Value::from)),
            ("round", self.round.clone().map(Value::from)),
            ("default", self.default.clone()),
            ("spec", self.spec.clone()),
        ];
        for (k, v) in fields {
            if let Some(v) = v {
                out[k] = v;
            }
        }
        if !self.categories.is_empty() {
            out["categories"] = serde_json::json!(self.categories);
        }
        out
    }

    /// The same type: kind, range, rounding (an int's unset one is
    /// truncate), categories in order, default and a matrix's spec as the
    /// matrix reads it.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let round = |t: &Self| match (&t.round, t.kind.as_str()) {
            (None, "int") => Some("truncate".to_owned()),
            (r, _) => r.clone(),
        };
        self.kind == other.kind
            && self.min == other.min
            && self.max == other.max
            && round(self) == round(other)
            && self.categories == other.categories
            && self.default == other.default
            && if self.kind == "matrix" {
                super::matrix_spec::same(self.spec.as_ref(), other.spec.as_ref())
            } else {
                self.spec == other.spec
            }
    }
}
