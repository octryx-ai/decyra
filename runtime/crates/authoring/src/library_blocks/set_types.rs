//! A matrix filter model without `types` of its own takes the types of the
//! formula set that binds its block (`- block: <name>` in a library formula
//! set): the set's types are written as a type catalogue of the bundle
//! (`decyra-compiled/type-catalogs/set-types.<set>.json`, the forms a
//! model's `types` reads) and the block names it, then the set's own
//! catalogues (`typeCatalogs`). The model's own `types` win at load. A block
//! bound by several sets with different types needs a catalogue of its own.

use std::collections::BTreeMap;

use decyra_model::Code;
use serde_json::{Map, Value, json};

use super::Def;
use crate::compile::Parsed;
use crate::emit::{OUT_DIR, Writer};
use crate::fields::Problems;

/// Per block name: the types of each set that binds it, by set name.
fn bindings(parsed: &Parsed) -> BTreeMap<String, BTreeMap<String, Value>> {
    let mut out: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    for set in &parsed.library.formula_sets {
        let mut blocks = Vec::new();
        called(set.value.get("set"), &mut blocks);
        let types = set.value.get("types").cloned().unwrap_or(Value::Null);
        for block in blocks {
            out.entry(block)
                .or_default()
                .insert(set.name.clone(), types.clone());
        }
    }
    out
}

/// The blocks a set's entries bind (`block: <name>`), nested ones too.
fn called(value: Option<&Value>, out: &mut Vec<String>) {
    match value {
        Some(Value::Object(map)) => {
            if let Some(Value::String(name)) = map.get("block") {
                out.push(name.clone());
            }
            map.values().for_each(|v| called(Some(v), out));
        }
        Some(Value::Array(items)) => items.iter().for_each(|v| called(Some(v), out)),
        _ => {}
    }
}

fn is_filter(def: &Def) -> bool {
    def.block.split('@').next() == Some("matrix_filter")
}

/// The one types value of the sets binding `def`; `None` when no set binds
/// it, a binding set has no types, or the sets differ.
fn one_types<'a>(
    def: &Def,
    bound: &'a BTreeMap<String, BTreeMap<String, Value>>,
) -> Option<(&'a str, &'a Value)> {
    let sets = bound.get(&def.name)?;
    let (first, types) = sets.iter().next()?;
    (types.is_object() && sets.values().all(|t| t == types)).then_some((first.as_str(), types))
}

/// The catalogue paths `def` names: the binding set's types, then the
/// set's own catalogues; the generated catalogue file is written.
pub(super) fn catalogues(parsed: &Parsed, def: &Def, w: &mut Writer) -> Option<Value> {
    if !is_filter(def) {
        return None;
    }
    let bound = bindings(parsed);
    let (set, types) = one_types(def, &bound)?;
    let name = format!("set-types.{set}");
    let path = format!("{OUT_DIR}/type-catalogs/{name}.json");
    w.text(&path, &Value::Object(readable(types)).to_string());
    let used = match types.get("use") {
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let paths = std::iter::once(path).chain(
        used.iter()
            .map(|u| format!("{OUT_DIR}/type-catalogs/{u}.json")),
    );
    Some(json!(paths.collect::<Vec<_>>()))
}

/// The entries of a set's `types` a filter model reads: types by name,
/// groups with `names`, short forms `<type>: [names]`; templates
/// (`for`/`in`) and `use` are left out.
fn readable(types: &Value) -> Map<String, Value> {
    let plain = ["int", "float", "text", "bool"];
    (types.as_object().into_iter().flatten())
        .filter(|(k, v)| match v {
            Value::Object(def) => !def.contains_key("for") && !def.contains_key("in"),
            Value::Array(_) => plain.contains(&k.as_str()),
            _ => false,
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// A matrix filter block that sets with different types bind, whose model
/// has no `types` of its own: it needs a catalogue (`types: {use: …}`).
pub(crate) fn check(parsed: &Parsed, p: &mut Problems) {
    let bound = bindings(parsed);
    for def in parsed.library.defs.iter().filter(|d| is_filter(d)) {
        let Some(sets) = bound.get(&def.name) else {
            continue;
        };
        let mut types = sets.values();
        let first = types.next();
        if types.all(|t| Some(t) == first) || model_has_types(parsed, def) != Some(false) {
            continue;
        }
        let names: Vec<&str> = sets.keys().map(String::as_str).collect();
        let message = format!(
            "block '{}': its model has no `types` and the sets binding it ({}) declare different types; give the model a type catalogue (`types: {{use: …}}`)",
            def.name,
            names.join(", ")
        );
        p.push(def.src.problem(Code::Authoring, message));
    }
}

/// Whether the block's model declares `types`; `None` when the model file
/// cannot be read.
fn model_has_types(parsed: &Parsed, def: &Def) -> Option<bool> {
    let model = def.settings.get("model")?;
    if let Value::Object(inline) = model {
        return Some(inline.contains_key("types"));
    }
    // The library already wrote the reference relative to the solution.
    let rel = model.as_str()?.split('#').next()?.to_owned();
    let text = if let Some(text) = parsed.tree.expanded.get(&rel) {
        text.clone()
    } else {
        let at =
            (parsed.tree.origins.get(&rel)).map_or_else(|| parsed.root.join(&rel), Clone::clone);
        std::fs::read_to_string(at).ok()?
    };
    let value = decyra_model::data_file::parse(&rel, &text).ok()?;
    Some(value.get("types").is_some())
}
