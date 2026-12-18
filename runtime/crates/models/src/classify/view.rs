//! The classifiers as a reader sees them: per classifier what it reads,
//! what it gives, and its rows (the values and the class they map to), the
//! short forms and shared tables resolved as a run resolves them.

use serde_json::{Value, json};

/// The display form of a model (its includes already resolved).
pub fn view(model: &Value) -> crate::Fallible<Value> {
    // The shared table a classifier names, before the tables are resolved away.
    let table_of = |name: &str| {
        (model["classifiers"].as_array().into_iter().flatten())
            .find(|c| c["name"] == name)
            .and_then(|c| c["table"].as_str())
            .map(str::to_owned)
    };
    let model = super::read(model)?;
    let chain = super::chain(&model.classifiers)?;
    let classifiers: Vec<Value> = (model.classifiers.iter().zip(&chain))
        .map(|(c, earlier)| {
            let rows: Vec<Value> = (c.entries.iter())
                .map(|e| {
                    json!({"to": e.to, "values": e.values, "ignoreCase": e.ignore_case,
                           "wildcards": key(e.wildcards)})
                })
                .collect();
            json!({
                "name": c.name,
                "reads": c.field.as_ref().unwrap_or(&c.name),
                "readsResultOf": earlier.map(|j| &model.classifiers[j].name),
                "target": key(c.target), "categories": c.categories, "default": c.default,
                "precedence": key(c.precedence), "numericRanges": c.numeric_ranges,
                "table": table_of(&c.name), "rows": rows,
            })
        })
        .collect();
    Ok(json!({"classifiers": classifiers}))
}

/// A setting's name as a model writes it (`ExactFirst` → `exactFirst`).
fn key(value: impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().collect::<String>() + chars.as_str()
    })
}
