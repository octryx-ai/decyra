//! The profile steps inside the blocks of the solution (`kind: Block`, or
//! `blocks:` of the library implemented by a resource), and the walk over
//! processors that finds every built-in block call with the resources it
//! lies in.

use serde_json::Value;

use crate::procs::{Kind, Proc};
use crate::producers::{Known, Scope};
use crate::profiles::{Blocks, Touch};

/// A built-in block call met by `walk`: the resources it lies in (outermost
/// first), the block and its settings.
pub(crate) type Visit<'v> = dyn FnMut(&[String], &str, &Value) + 'v;

/// The profile steps inside block `name` of the solution.
pub(crate) fn of<'k>(known: &'k Known, name: &str) -> &'k [Touch] {
    let blocks = known.blocks.get_or_init(|| compute(known));
    blocks.get(name).map_or(&[], Vec::as_slice)
}

fn compute(known: &Known) -> Blocks {
    let mut out = Blocks::new();
    for doc in &known.documents {
        let name = doc.pointer("/metadata/name").and_then(Value::as_str);
        if let (Some("Block"), Some(name)) = (doc.get("kind").and_then(Value::as_str), name) {
            let mut scope = Scope::new();
            known.of_document(doc, &mut scope);
            let mut touches = Vec::new();
            nodes(doc, known, &scope, &mut touches);
            out.insert(name.to_owned(), touches);
        }
    }
    let library = &known.parsed.library;
    for block in &library.blocks {
        let resource = (block
            .value
            .pointer("/implementation/resource")
            .and_then(Value::as_str))
        .and_then(|r| r.split_once('@'))
        .and_then(|(label, version)| library.find(label, Some(version)).ok());
        let mut touches = Vec::new();
        if let Some(resource) = resource {
            let mut scope = Scope::new();
            known.of_procs(&resource.procs, &mut scope, &mut vec![resource.key()]);
            let mut add = |_: &[String], block: &str, body: &Value| {
                let base = block.split('@').next().unwrap_or_default();
                crate::profiles::touch(base, body, known, &scope, &mut touches);
            };
            walk(known, &resource.procs, &mut vec![resource.key()], &mut add);
        }
        out.insert(block.name.clone(), touches);
    }
    out
}

/// Every built-in block call among processors, through the resources they
/// call (each resource once per path).
pub(crate) fn walk(known: &Known, list: &[Proc], trail: &mut Vec<String>, f: &mut Visit) {
    for proc in list {
        match &proc.kind {
            Kind::Block { block, body, .. } => f(trail, block, body),
            Kind::Resource { label, version } => {
                let Ok(found) = known.parsed.library.find(label, version.as_deref()) else {
                    continue;
                };
                if !trail.contains(&found.key()) {
                    trail.push(found.key());
                    walk(known, &found.procs, trail, f);
                    trail.pop();
                }
            }
            Kind::Branch(lanes) => lanes.iter().for_each(|lane| walk(known, lane, trail, f)),
            Kind::If {
                then, otherwise, ..
            } => {
                walk(known, then, trail, f);
                walk(known, otherwise, trail, f);
            }
            Kind::Switch(cases) => cases.iter().for_each(|c| walk(known, &c.procs, trail, f)),
            Kind::Script { .. } | Kind::FormulaSet { .. } => {}
        }
    }
}

/// Every node or step inside `value` that names a profile schema.
fn nodes(value: &Value, known: &Known, scope: &Scope, out: &mut Vec<Touch>) {
    match value {
        Value::Object(map) => {
            if let Some(kind) = map.get("type").and_then(Value::as_str) {
                crate::profiles::touch(kind, value, known, scope, out);
            } else if let [(block, body)] = map.iter().collect::<Vec<_>>().as_slice() {
                let base = block.split('@').next().unwrap_or_default();
                crate::profiles::touch(base, body, known, scope, out);
            }
            map.values().for_each(|v| nodes(v, known, scope, out));
        }
        Value::Array(items) => items.iter().for_each(|v| nodes(v, known, scope, out)),
        _ => {}
    }
}
