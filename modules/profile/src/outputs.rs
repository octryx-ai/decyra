//! What a `profile_read` node puts out, for the variable catalog: per key
//! its status and per field its value (typed by the field type), state and
//! `since`, so rules can test whether a field is complete. Literal keys
//! name their profile (`0.value.events`); keys from an expression are `N`
//! with the fields of every profile type.

use std::collections::BTreeMap;

use decyra_sdk::Variable;
use serde_json::Value;

use crate::schema::Schema;

pub fn read(schema: &Schema, keys: &Value, view: bool, overlay: bool) -> Vec<Variable> {
    let mut variables = Vec::new();
    for (slot, fields) in slots(schema, keys, view) {
        variables.push(Variable::new(format!("{slot}.status"), "text"));
        variables.push(Variable::new(format!("{slot}.error"), "text"));
        variables.push(Variable::new(format!("{slot}.version"), "number"));
        if overlay {
            variables.push(Variable::new(format!("{slot}.overlay"), "text"));
        }
        for (name, kind) in fields {
            variables.push(Variable::new(format!("{slot}.value.{name}"), kind));
            variables.push(Variable::new(format!("{slot}.fields.{name}.state"), "text"));
            variables.push(Variable::new(
                format!("{slot}.fields.{name}.since"),
                "number",
            ));
        }
    }
    variables
}

/// Each key's place in the output with the active fields and value types
/// of its profile.
fn slots(
    schema: &Schema,
    keys: &Value,
    view: bool,
) -> Vec<(String, BTreeMap<String, &'static str>)> {
    let fields = |profile: &str| {
        let specs = schema.specs(profile).unwrap_or_default();
        (specs.iter().filter(|s| s.is_active()))
            .map(|s| (s.name.clone(), s.field.value_type(view)))
            .collect::<BTreeMap<_, _>>()
    };
    let literal: Option<Vec<&str>> = keys.as_array().and_then(|keys| {
        keys.iter()
            .map(|key| key.get("profile")?.as_str().filter(|p| !p.contains("${")))
            .collect()
    });
    if let Some(profiles) = literal {
        return (profiles.iter().enumerate())
            .map(|(i, profile)| (i.to_string(), fields(profile)))
            .collect();
    }
    let mut all: BTreeMap<String, &'static str> = BTreeMap::new();
    for (profile, _) in schema.profiles() {
        for (name, kind) in fields(profile) {
            let known = all.entry(name).or_insert(kind);
            if *known != kind {
                *known = "any";
            }
        }
    }
    vec![("N".to_owned(), all)]
}
