//! `types: {use: <catalogue>}` in a matrix filter model: the entries of the
//! named type catalogues in place of `use`, the model's own declarations
//! winning. A model without `types` takes the catalogues its block names
//! (`typeCatalogs`, the binding set's types written at compile time).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// The catalogue names of a model's `types: {use: …}` (a text or a list).
pub fn uses(model: &Value) -> Vec<String> {
    match model.get("types").and_then(|t| t.get("use")) {
        Some(Value::String(name)) => vec![name.clone()],
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// `model` with its `types.use` replaced by the catalogues' entries (the
/// first catalogue that has an entry gives it), then its own.
pub fn apply(model: &Value, catalogues: &BTreeMap<String, Map<String, Value>>) -> Value {
    let names = uses(model);
    if names.is_empty() {
        return model.clone();
    }
    let mut model = model.clone();
    let Some(types) = model.get_mut("types").and_then(Value::as_object_mut) else {
        return model;
    };
    types.remove("use");
    let mut merged = Map::new();
    for name in &names {
        for (k, v) in catalogues.get(name).into_iter().flatten() {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    merged.extend(std::mem::take(types));
    *types = merged;
    model
}

/// `model` with `types: {use: …}` naming the block's catalogues
/// (`typeCatalogs`: bundle paths), when the model has no `types` of its own.
pub fn with_block_catalogues(model: &Value, settings: &Map<String, Value>) -> Value {
    let Some(Value::Array(paths)) = settings.get("typeCatalogs") else {
        return model.clone();
    };
    if model.get("types").is_some() || !model.is_object() {
        return model.clone();
    }
    let names: Vec<Value> = (paths.iter().filter_map(Value::as_str))
        .filter_map(|p| p.rsplit('/').next()?.strip_suffix(".json"))
        .map(|n| Value::String(n.to_owned()))
        .collect();
    let mut model = model.clone();
    model["types"] = serde_json::json!({"use": names});
    model
}
