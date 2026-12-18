//! `defaults` of a model: settings written once for every item of a list
//! (each classifier, each filter, each output) instead of on each; an
//! item's own setting wins. Applied to the model before it is read
//! strictly, so a misspelled default fails like a misspelled setting.

use serde_json::{Map, Value};

/// Removes `defaults` from `model` and gives it (an empty map without).
pub fn take(model: &mut Map<String, Value>) -> Result<Map<String, Value>, String> {
    match model.remove("defaults") {
        None => Ok(Map::new()),
        Some(Value::Object(d)) => Ok(d),
        Some(_) => Err("`defaults` is a map of settings".into()),
    }
}

/// Each item of the list `key` of `holder` gets every default it does not
/// set itself.
pub fn fill(holder: &mut Map<String, Value>, key: &str, defaults: &Map<String, Value>) {
    if defaults.is_empty() {
        return;
    }
    let Some(Value::Array(items)) = holder.get_mut(key) else {
        return;
    };
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        for (k, v) in defaults {
            item.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}
