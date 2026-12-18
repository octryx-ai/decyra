//! `untyped-read`: in a list-form formula set with types, an untyped name of
//! the set read before an entry surely assigns it. It is blank there (an
//! untyped name's default), not the default a type would give; usually a
//! forgotten type or an entry in the wrong place. A conditional entry
//! `x: IF(c, new, x)` (also the entries of an `if` group) does not surely
//! assign `x`; its own `x` only keeps the value and is no read. For
//! `decyra check`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::config::{self, FormulaConfig};
use crate::model_types::PortsMap;
use crate::parser::{self, Expr, Kind};
use crate::set::Entry;

/// The warnings of the formula steps of the compiled bundle in `files`, one
/// per step as written (`authoredAt`) and name.
pub fn warnings(files: &BTreeMap<String, String>, ports: &PortsMap) -> Vec<Value> {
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
            formula_steps(&value, &mut steps);
            for step in steps {
                let place = crate::usage::place(step);
                for (name, entry, block) in reads(step, &read, ports) {
                    if seen.insert((place.clone(), name.clone())) {
                        let by = block.as_ref().map_or_else(String::new, |b| {
                            format!(", as the input field '{name}' of block '{b}'")
                        });
                        let message = format!(
                            "{place}: '{name}' is read (entry {entry}{by}) before an entry surely assigns it and has no type: it is blank there; give it a type or assign it first"
                        );
                        out.push(json!({"code": "untyped-read", "message": message,
                                        "params": {"step": place, "name": name, "entry": entry, "block": block}}));
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn formula_steps<'v>(
    value: &'v Value,
    out: &mut Vec<&'v serde_json::Map<String, Value>>,
) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(step)) = map.get("formula")
                && step.contains_key("set")
            {
                out.push(step);
            }
            map.values().for_each(|v| formula_steps(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| formula_steps(v, out)),
        _ => {}
    }
}

/// The set's entries expanded, with its typed names (its own and its
/// scopes'); none for a set without types or as a map.
fn expanded(
    step: &serde_json::Map<String, Value>,
    files: config::Files<'_>,
    ports: &PortsMap,
) -> Option<(config::Expanded, BTreeSet<String>)> {
    let config = step_config(step)?;
    let outputs = &crate::program::kept(&config);
    let x = crate::model_types::expand(config.set.as_ref()?, files, ports, outputs).ok()?;
    let mut declared = config.types.clone();
    declared.extend(x.types.clone());
    let catalogue = crate::catalogue::types(&config, &x, &declared, files).ok()?;
    let derived = x.derived.keys().cloned();
    let typed: BTreeSet<String> = (declared
        .into_keys()
        .chain(catalogue.into_keys())
        .chain(derived))
    .collect();
    (x.ordered && !typed.is_empty()).then_some((x, typed))
}

/// The settings of a compiled formula step that a set's analysis reads.
pub(crate) fn step_config(step: &serde_json::Map<String, Value>) -> Option<FormulaConfig> {
    const KEYS: [&str; 11] = [
        "formula",
        "set",
        "outputs",
        "types",
        "availableTypes",
        "typeCatalogs",
        "numbers",
        "compare",
        "divideByZero",
        "maxExprDepth",
        "bind",
    ];
    let body: serde_json::Map<String, Value> = (step.iter())
        .filter(|(k, _)| KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    crate::parse_config::<FormulaConfig>(&body).ok()
}

/// (name, entry from 1, the block whose input it is) of each untyped name
/// read before it is surely assigned, first read only.
fn reads(
    step: &serde_json::Map<String, Value>,
    files: config::Files<'_>,
    ports: &PortsMap,
) -> Vec<(String, usize, Option<String>)> {
    let Some((x, typed)) = expanded(step, files, ports) else {
        return Vec::new();
    };
    let assigned: BTreeSet<&str> = (x.entries.iter())
        .filter_map(|e| match e {
            Entry::Assign { name, .. } => Some(name.as_str()),
            Entry::StopIf(_) => None,
        })
        .collect();
    let (mut sure, mut warned, mut out) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for (i, entry) in x.entries.iter().enumerate() {
        let (name, text) = match entry {
            Entry::Assign { name, formula } => (Some(name.as_str()), formula),
            Entry::StopIf(text) => (None, text),
        };
        let Ok(expr) = parser::parse(text) else {
            continue;
        };
        let keeps = name.filter(|n| conditional(n, &expr));
        for read in crate::names::free(&expr)
            .into_iter()
            .filter(|r| Some(r.as_str()) != keeps)
        {
            // Hidden names of the expansion (`loop__1`, `if__1`, …) are never reported.
            let untyped = assigned.contains(read.as_str())
                && !typed.contains(&read)
                && !x.hidden.contains(&read);
            if untyped && !sure.contains(&read) && warned.insert(read.clone()) {
                let entry = x.origins.get(i).copied().unwrap_or(i + 1);
                out.push((read, entry, block_of(&expr)));
            }
        }
        if let Some(name) = name
            && keeps.is_none()
        {
            sure.insert(name.to_owned());
        }
    }
    out
}

/// The block a `BLOCK("name", input)` entry calls (a set's `block` entry).
fn block_of(e: &Expr) -> Option<String> {
    match &e.kind {
        Kind::Call(f, args) if f.eq_ignore_ascii_case("BLOCK") => {
            match args.first().map(|a| &a.kind) {
                Some(Kind::Text(name)) => Some(name.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `IF(c, new, name)` or `IF(c, name, new)`: assigns only on one branch.
fn conditional(name: &str, e: &Expr) -> bool {
    let is_name = |a: &Expr| matches!(&a.kind, Kind::Path(p) if p.len() == 1 && p[0] == name);
    matches!(&e.kind, Kind::Call(f, args) if f.eq_ignore_ascii_case("IF")
        && args.len() == 3 && (is_name(&args[1]) || is_name(&args[2])))
}
