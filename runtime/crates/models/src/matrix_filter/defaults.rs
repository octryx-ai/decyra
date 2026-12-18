//! `defaults` of a matrix filter model (`crate::defaults`): for every
//! filter, for every output of every filter, and per output function
//! (`byFunction`: how a result of that function is stored when its output
//! says nothing; before `output`).

use serde_json::{Map, Value};

/// `defaults: {filter: {…}, output: {…}}`: settings of every filter and of
/// every output of every filter, unless the filter or output sets its own.
pub(super) fn apply(model: &mut Map<String, Value>) -> Result<(), String> {
    let mut defaults = crate::defaults::take(model)?;
    let mut part = |key: &str| match defaults.remove(key) {
        None => Ok(Map::new()),
        Some(Value::Object(d)) => Ok(d),
        Some(_) => Err(format!("`defaults.{key}` is a map of settings")),
    };
    let (filter, output) = (part("filter")?, part("output")?);
    let by_function = by_function(part("byFunction")?)?;
    if let Some(other) = defaults.keys().next() {
        return Err(format!(
            "`defaults` has `filter`, `output` and `byFunction`, not '{other}'"
        ));
    }
    crate::defaults::fill(model, "filters", &filter);
    fill_by_function(model, &by_function);
    fill_outputs(model, &output);
    Ok(())
}

/// `byFunction`: output function as written in the query form (`COUNT`,
/// `BOUNDED_SUM`, …) → its settings, keyed by today's aggregate (`count`).
fn by_function(written: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for (name, settings) in written {
        let op = super::query::op_of(&name.to_ascii_uppercase())
            .ok_or_else(|| format!("`defaults.byFunction`: no output function {name}"))?;
        if !settings.is_object() {
            return Err(format!("`defaults.byFunction.{name}` is a map of settings"));
        }
        out.insert(op.to_owned(), settings);
    }
    Ok(out)
}

/// Every output that says nothing of `type`, `clamp` or `round` gets the
/// settings of its function; an int of `boundedSum` without `clamp` is
/// clamped to the sum's own bounds.
fn fill_by_function(model: &mut Map<String, Value>, by: &Map<String, Value>) {
    if by.is_empty() {
        return;
    }
    let filters = model.get_mut("filters").and_then(Value::as_array_mut);
    let outputs = (filters
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut))
    .flat_map(|f| {
        f.get_mut("outputs")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
    })
    .filter_map(Value::as_object_mut);
    for o in outputs {
        let op = o.get("op").and_then(Value::as_str).unwrap_or("").to_owned();
        let Some(Value::Object(settings)) = by.get(&op) else {
            continue;
        };
        // One unit: an output that says how it is stored keeps its own way.
        if ["type", "clamp", "round"]
            .iter()
            .any(|k| o.contains_key(*k))
        {
            continue;
        }
        for (k, v) in settings {
            o.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let int = o.get("type").and_then(Value::as_str) == Some("int");
        if op == "boundedSum"
            && int
            && !o.contains_key("clamp")
            && let Some(bounds) = o.get("bounds").cloned()
        {
            o.insert("clamp".into(), bounds);
        }
    }
}

/// Every output of every filter gets the output defaults it does not set;
/// a stored type is no setting of the outputs that give rows or text.
fn fill_outputs(model: &mut Map<String, Value>, output: &Map<String, Value>) {
    let untyped = ["type", "round", "clamp"];
    let plain: Map<String, Value> = (output.iter())
        .filter(|(k, _)| !untyped.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let filters = model.get_mut("filters").and_then(Value::as_array_mut);
    for f in filters
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        let outputs = f.get_mut("outputs").and_then(Value::as_array_mut);
        for o in outputs
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            let op = o.get("op").and_then(Value::as_str).unwrap_or("");
            let rows = matches!(op, "text" | "values" | "rows" | "rowNumbers");
            for (k, v) in if rows { &plain } else { output } {
                o.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
}
