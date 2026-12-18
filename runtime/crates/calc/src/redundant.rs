//! `redundant-type` notes: a declared `text` or `bool` type (written in the
//! set or a scope, without other settings) whose removal changes nothing —
//! the name is surely assigned before anything reads it (so its type's
//! default is never seen) and every assignment already has that kind (so
//! nothing is converted); assigned, it is an output either way. Decided
//! conservatively: an assignment of unknown kind keeps the declaration.
//! For `decyra check --notes`, with the notes on block results' types
//! (`model_types`) and on `local: auto`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::config;
use crate::lexer::Op;
use crate::model_types::{PortsMap, expand};
use crate::parser::{self, Expr, Kind};
use crate::set::Entry;

/// The notes of the formula steps of the compiled bundle in `files`.
pub fn notes(files: &BTreeMap<String, String>, ports: &PortsMap) -> Vec<Value> {
    let read =
        |path: &str| (files.get(path).cloned()).ok_or_else(|| format!("file '{path}' not found"));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (path, text) in files.iter().filter(|(p, _)| crate::usage::pipeline(p)) {
        for doc in text.split("\n---\n") {
            let Ok(value) = decyra_model::data_file::parse(path, doc) else {
                continue;
            };
            let mut steps = Vec::new();
            crate::untyped::formula_steps(&value, &mut steps);
            for step in steps {
                let place = crate::usage::place(step);
                out.extend(auto_locals(step, &read, ports, &place));
                out.extend(crate::model_types::notes(step, &read, ports, &place));
                for (name, kind) in redundant(step, &read, ports) {
                    if seen.insert((place.clone(), name.clone())) {
                        let message = format!(
                            "{place}: the type `{kind}` of '{name}' changes nothing (surely assigned before any read, always a {kind}); it can go"
                        );
                        out.push(json!({"code": "redundant-type", "message": message,
                                        "params": {"step": place, "name": name, "type": kind}}));
                    }
                }
            }
        }
    }
    out
}

/// (name, kind) of each declaration of `step` that changes nothing.
fn redundant(
    step: &serde_json::Map<String, Value>,
    files: config::Files<'_>,
    ports: &PortsMap,
) -> Vec<(String, String)> {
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
    if !x.ordered {
        return Vec::new();
    }
    let mut declared = config.types.clone();
    declared.extend(x.types.clone());
    // A block result's name: `model_types` compares it with the model.
    (declared
        .iter()
        .filter(|(name, _)| !x.derived.contains_key(*name)))
    .filter_map(|(name, def)| {
        let kind = def.plain_kind()?;
        unchanged(name, kind, &x.entries).then(|| (name.clone(), kind.to_owned()))
    })
    .collect()
}

/// Whether `name` is assigned before anything reads it or a `stopIf` can
/// end the set, and every assignment is statically of `kind`.
fn unchanged(name: &str, kind: &str, entries: &[Entry]) -> bool {
    let mut assigned = false;
    for entry in entries {
        let (target, text) = match entry {
            Entry::Assign { name, formula } => (Some(name.as_str()), formula),
            Entry::StopIf(text) => (None, text),
        };
        let Ok(expr) = parser::parse(text) else {
            return false;
        };
        let reads = crate::names::free(&expr).contains(name);
        if !assigned && (reads || target.is_none()) {
            return false;
        }
        if target == Some(name) {
            if static_kind(&expr) != Some(kind) {
                return false;
            }
            assigned = true;
        }
    }
    assigned
}

/// `text` or `bool` when the formula surely gives that kind (never blank).
fn static_kind(e: &Expr) -> Option<&'static str> {
    match &e.kind {
        Kind::Text(_) | Kind::Binary(Op::Concat, ..) => Some("text"),
        Kind::Bool(_) | Kind::Binary(Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge, ..) => {
            Some("bool")
        }
        Kind::Call(f, args) => match (f.to_ascii_uppercase().as_str(), args.as_slice()) {
            ("TO_TEXT", _) => Some("text"),
            ("AND" | "OR" | "NOT" | "ISBLANK" | "IN", _) => Some("bool"),
            ("IF", [_, a, b]) => static_kind(a).filter(|k| static_kind(b) == Some(k)),
            _ => None,
        },
        _ => None,
    }
}

/// `auto-local` notes: per scope with `local: auto`, the names it made local.
fn auto_locals(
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
    (x.auto.into_iter())
        .map(|(scope, names)| {
            let list = if names.is_empty() { "none".to_owned() } else { names.join(", ") };
            let message = format!("{place}: scope '{scope}': local by `local: auto`: {list}");
            json!({"code": "auto-local", "message": message, "params": {"step": place, "scope": scope, "names": names}})
        })
        .collect()
}
