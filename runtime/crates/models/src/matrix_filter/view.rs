//! The filters as a reader sees them: per filter the list it scans, its
//! condition as written and as groups of single conditions, how many rows
//! it looks at, and what it gives (the function as written and how the
//! value is stored). The model is read as strictly as a run reads it.

use serde_json::{Map, Value, json};

/// Keys of a model that are settings, not a group of filters.
const SETTINGS: [&str; 7] = [
    "types",
    "columns",
    "lists",
    "numberText",
    "nonNumber",
    "filters",
    "defaults",
];

/// The display form of a model (its includes and type catalogues resolved).
pub fn view(model: &Value) -> crate::Fallible<Value> {
    let resolved = super::resolve(model)?;
    let written = written(model);
    let lowered = resolved["filters"].as_array().cloned().unwrap_or_default();
    let mut seen: Map<String, Value> = Map::new();
    let mut filters = Vec::with_capacity(lowered.len());
    for (n, filter) in lowered.iter().enumerate() {
        let source = written.get(n);
        let list = filter["rows"].as_str().unwrap_or_default();
        let index = seen.get(list).and_then(Value::as_u64).unwrap_or(0);
        seen.insert(list.to_owned(), json!(index + 1));
        let outputs: Vec<Value> = (filter["outputs"].as_array().into_iter().flatten())
            .map(|o| output(o, source))
            .collect();
        filters.push(json!({
            "list": filter["rows"], "index": index,
            "source": source.map(|s| s.place.clone()),
            "where": source.and_then(|s| s.filter.get("where")),
            "when": filter["when"],
            "scan": filter.get("scan").cloned().unwrap_or_else(|| json!("first")),
            "count": filter.get("count").cloned().unwrap_or_else(|| json!(0)),
            "outputs": outputs,
        }));
    }
    Ok(json!({"lists": resolved["lists"], "filters": filters}))
}

/// A filter as the model writes it, with where it stands: in a group (a
/// list's name) or in `filters`, and its position there.
struct Written<'m> {
    filter: &'m Value,
    place: Value,
}

/// The written filters in the order they are read: `filters` and the
/// groups as the model's keys stand.
fn written(model: &Value) -> Vec<Written<'_>> {
    let mut out = Vec::new();
    for (key, value) in model.as_object().into_iter().flatten() {
        let Value::Array(list) = value else {
            continue;
        };
        if key != "filters" && SETTINGS.contains(&key.as_str()) {
            continue;
        }
        for (index, filter) in list.iter().enumerate() {
            let place = if key == "filters" {
                json!({"filters": index})
            } else {
                json!({"group": key, "index": index})
            };
            out.push(Written { filter, place });
        }
    }
    out
}

/// An output as it is stored, with the function as written (`COUNT()`).
fn output(lowered: &Value, source: Option<&Written<'_>>) -> Value {
    let mut out = lowered.as_object().cloned().unwrap_or_default();
    let name = lowered["name"].as_str().unwrap_or_default();
    let spec = source.and_then(|s| s.filter.get("outputs")?.get(name));
    let text = spec.and_then(|s| s.as_str().or_else(|| s.get("is")?.as_str()));
    if let Some(text) = text {
        let function = text.split('(').next().unwrap_or(text).trim();
        out.insert("written".into(), json!(text));
        out.insert("function".into(), json!(function.to_ascii_uppercase()));
    }
    Value::Object(out)
}
