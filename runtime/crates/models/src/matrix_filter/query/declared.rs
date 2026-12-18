//! The declared types of a query-form model and what they give an output.

use serde_json::{Map, Value, json};

/// `type`, `round`, `clamp` and an empty output's `default` from the
/// output's declared type (int: `type: int`, its round or `truncate`).
pub(super) fn from_type(
    t: &Value,
    settings: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), String> {
    let (min, max) = (t.get("min"), t.get("max"));
    match kind(t) {
        "int" => {
            out.insert("type".into(), json!("int"));
            out.insert("round".into(), json!(round(t.get("round"))?));
        }
        "float" => {
            out.insert("type".into(), json!("float"));
        }
        "bool" => {
            out.insert("type".into(), json!("bool"));
        }
        _ => return Ok(()),
    }
    if let (Some(lo), Some(hi)) = (min, max) {
        out.insert("clamp".into(), json!([lo, hi]));
    }
    if settings.get("onEmpty").and_then(Value::as_str) == Some("default")
        && !settings.contains_key("default")
    {
        out.insert(
            "default".into(),
            t.get("default").cloned().unwrap_or_else(|| json!(0)),
        );
    }
    Ok(())
}

/// An int type's `round` as an output's: `truncate` (also when none),
/// `halfUp` (half away from zero) as `round`, `floor`.
fn round(written: Option<&Value>) -> Result<&'static str, String> {
    match written.and_then(Value::as_str) {
        None | Some("truncate") => Ok("truncate"),
        Some("halfUp") => Ok("round"),
        Some("floor") => Ok("floor"),
        Some(other) => Err(format!(
            "the type's round '{other}' has no output form (truncate, halfUp, floor); write `round` on the output"
        )),
    }
}

/// The declared types, one entry per name: `{name: {type, …}}`, groups
/// `{type, …, names: […]}` and short forms `float: [a, b]`.
pub(super) fn declared(types: Option<&Value>) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    let Some(types) = types else {
        return Ok(out);
    };
    let Some(types) = types.as_object() else {
        return Err("matrix_filter: `types` is a mapping".into());
    };
    for (key, value) in types {
        match value {
            Value::Array(names) => {
                for n in names.iter().filter_map(Value::as_str) {
                    out.insert(n.to_owned(), json!({"type": key}));
                }
            }
            Value::Object(def) if def.contains_key("names") => {
                let mut one = def.clone();
                let names = one.remove("names").unwrap_or_default();
                for n in names
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    out.insert(n.to_owned(), Value::Object(one.clone()));
                }
            }
            Value::Object(_) => {
                out.insert(key.clone(), value.clone());
            }
            _ => {
                return Err(format!(
                    "matrix_filter: types '{key}': a type or a list of names"
                ));
            }
        }
    }
    Ok(out)
}

pub(super) fn kind(t: &Value) -> &str {
    t.get("type").and_then(Value::as_str).unwrap_or_default()
}
