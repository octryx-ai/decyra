//! The types block results bring from their model, for `decyra check`: the
//! set expanded with the bundle's block ports, and the notes `model-type`
//! (a name takes its block result's type), `redundant-type` (its own
//! declaration says the same) and `type-differs` (its own declaration wins
//! over a different one).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::config::{self, Expanded};

/// The ports of the bundle's blocks by name.
pub type PortsMap = BTreeMap<String, decyra_values::ports::Ports>;

/// The set expanded with the blocks `ports` knows; where a block is not
/// known, as the written entries only (its results unseen).
pub(crate) fn expand(
    set: &config::SetDef,
    files: config::Files<'_>,
    ports: &PortsMap,
    outputs: &[String],
) -> Result<Expanded, String> {
    let ask = |name: &str| {
        (ports.get(name).cloned().map(Some)).ok_or_else(|| format!("block '{name}': not known"))
    };
    config::entries_with(set, (files, config::Blocks::Known(&ask)), outputs)
        .or_else(|_| config::entries_with(set, (files, config::Blocks::Skip), outputs))
}

/// The notes of one step about its block results' types.
pub(crate) fn notes(
    step: &serde_json::Map<String, Value>,
    files: config::Files<'_>,
    ports: &PortsMap,
    place: &str,
) -> Vec<Value> {
    let Some(config) = crate::untyped::step_config(step) else {
        return Vec::new();
    };
    let Some(set) = config.set.as_ref() else {
        return Vec::new();
    };
    let outputs = &crate::program::kept(&config);
    let Ok(x) = expand(set, files, ports, outputs) else {
        return Vec::new();
    };
    let mut declared = config.types.clone();
    declared.extend(x.types.clone());
    (x.derived.iter())
        .map(|(name, ty)| note(place, name, ty, declared.get(name)))
        .collect()
}

/// The note on `name`, which its block result types `ty`: no declaration,
/// only the matrix behaviour, the same type, or a different one.
fn note(place: &str, name: &str, ty: &Value, own: Option<&crate::typed::TypeDef>) -> Value {
    let params =
        |own: Option<Value>| json!({"step": place, "name": name, "type": ty, "declared": own});
    let Some(own) = own else {
        let message = format!("{place}: '{name}' takes its block result's type {ty}");
        return json!({"code": "model-type", "message": message, "params": params(None)});
    };
    let shown = own.shown();
    if own.behaviour_only() {
        return behaviour_note(place, name, own, &params(Some(shown)));
    }
    let model = crate::typed::types(json!({name: ty})).ok();
    let model = model.as_ref().and_then(|m| m.get(name));
    if model.is_some_and(|m| m.same(own)) {
        let message = format!(
            "{place}: the type of '{name}' is the one its block result brings ({ty}); it can go"
        );
        return json!({"code": "redundant-type", "message": message, "params": params(Some(shown))});
    }
    let message = format!(
        "{place}: '{name}' is declared {shown}, its block result brings {ty}; the declaration wins"
    );
    json!({"code": "type-differs", "message": message, "params": params(Some(shown))})
}

/// A declaration of only the matrix behaviour, completed by the block's
/// columns: redundant when that behaviour is the platform's.
fn behaviour_note(place: &str, name: &str, own: &crate::typed::TypeDef, params: &Value) -> Value {
    if own.default_behaviour() {
        let message = format!(
            "{place}: '{name}' takes its columns from its block result and declares only the default matrix behaviour; it can go"
        );
        return json!({"code": "redundant-type", "message": message, "params": params});
    }
    let message = format!(
        "{place}: '{name}' takes its columns from its block result; its declaration adds the matrix behaviour"
    );
    json!({"code": "model-type", "message": message, "params": params})
}
