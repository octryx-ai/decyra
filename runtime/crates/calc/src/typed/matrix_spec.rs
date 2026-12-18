//! A `matrix` type's spec as the matrix reads it: compared with defaults
//! filled in and numbers as numbers, and a declaration that gives only the
//! matrix behaviour (no `columns`) completed by the columns a block brings.

use serde_json::{Map, Value, json};

use super::TypeDef;

/// The keys of the matrix behaviour and their defaults.
const BEHAVIOUR: [(&str, &str); 3] = [
    ("insert", "descending"),
    ("ties", "newFirst"),
    ("round", "truncate"),
];

impl TypeDef {
    /// Its matrix behaviour is the platform's: no `maxRows` of its own and
    /// `insert`, `ties`, `round`, `clamp` absent or their defaults.
    pub(crate) fn default_behaviour(&self) -> bool {
        let Some(spec) = self.spec.as_ref().and_then(Value::as_object) else {
            return true;
        };
        let known = |k: &String| matches!(k.as_str(), "insert" | "ties" | "round" | "clamp");
        spec.keys().all(known)
            && BEHAVIOUR
                .iter()
                .all(|(k, d)| spec.get(*k).is_none_or(|v| v == d))
            && spec.get("clamp").is_none_or(|v| v == &json!(true))
    }
}

/// Two specs the same matrix: columns, rows and behaviour, defaults filled
/// in, numbers compared as numbers.
pub(crate) fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    normal(a) == normal(b)
}

fn normal(spec: Option<&Value>) -> Value {
    let empty = Map::new();
    let s = spec.and_then(Value::as_object).unwrap_or(&empty);
    let mut out = json!({
        "maxRows": number(s.get("maxRows")).unwrap_or(0.0),
        "clamp": s.get("clamp").cloned().unwrap_or(json!(true)),
        "columns": (s.get("columns").and_then(Value::as_array).into_iter().flatten())
            .map(column).collect::<Vec<_>>(),
    });
    for (k, d) in BEHAVIOUR {
        out[k] = s.get(k).cloned().unwrap_or(json!(d));
    }
    out
}

/// A column with its default as the matrix fills it in (0, "", the first
/// category, false) and its numbers as floats.
fn column(c: &Value) -> Value {
    let kind = c["type"].as_str().unwrap_or_default();
    let categories = c["categories"].as_array().cloned().unwrap_or_default();
    let zero = match kind {
        "int" | "float" => json!(0.0),
        "category" => categories.first().cloned().unwrap_or(json!("")),
        "bool" => json!(false),
        _ => json!(""),
    };
    let default = match c.get("default") {
        Some(Value::Number(n)) => json!(n.as_f64()),
        Some(v) if !v.is_null() => v.clone(),
        _ => zero,
    };
    json!({"name": c["name"], "type": kind, "min": number(c.get("min")), "max": number(c.get("max")),
        "categories": categories, "default": default, "round": c.get("round").cloned().unwrap_or(Value::Null)})
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}
