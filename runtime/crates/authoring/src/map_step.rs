//! A `map` step in the stream model: it reads the maps it starts from and
//! merges, and what the templates of `set` and `default` name — not the
//! field names of its operations, which name keys of the map, not values
//! of the stream. `fields` lists those keys for the flow chart.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

/// The block name.
pub(crate) const MAP: &str = "map";

/// Candidate fields of the stream a `map` step reads.
pub(crate) fn reads(body: &Value, out: &mut BTreeSet<String>) {
    for key in ["from", "merge"] {
        if let Some(value) = body.get(key) {
            crate::reads::of_value(value, out);
        }
    }
    for key in ["set", "default"] {
        let values = body.get(key).and_then(Value::as_object).into_iter();
        for value in values.flat_map(Map::values) {
            templates(value, out);
        }
    }
    if let Some(when) = body.get("if").and_then(Value::as_str) {
        crate::reads::of_expression(when, out);
    }
}

/// `{set, renamed, copied, dropped, defaulted}`: the keys each operation
/// writes or removes, as written; `kept` too when the step keeps only some.
pub(crate) fn fields(body: &Value) -> Value {
    let names = |key: &str| -> Vec<&str> {
        let keys = body.get(key).and_then(Value::as_object).into_iter();
        keys.flat_map(Map::keys).map(String::as_str).collect()
    };
    let pairs = |key: &str| body.get(key).cloned().unwrap_or_else(|| json!({}));
    let dropped = body.get("drop").cloned().unwrap_or_else(|| json!([]));
    let mut fields = json!({"set": names("set"), "renamed": pairs("rename"), "copied": pairs("copy"),
           "dropped": dropped, "defaulted": names("default")});
    if let (Some(kept), Some(map)) = (body.get("keep"), fields.as_object_mut()) {
        map.insert("kept".into(), kept.clone());
    }
    fields
}

/// Names in the `${…}` parts of a value; plain texts are literals here.
fn templates(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(text) if text.contains("${") => crate::reads::of_value(value, out),
        Value::Array(items) => items.iter().for_each(|v| templates(v, out)),
        Value::Object(map) => map.values().for_each(|v| templates(v, out)),
        _ => {}
    }
}
