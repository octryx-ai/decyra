//! `NodeType::ports` of the model blocks (`classify`, `matrix_filter`,
//! `fuzzy`): what the model reads and gives by name, over all its variants.

use std::sync::Arc;

use decyra_sdk::Ports;

/// One `Ports` of several (a model per variant): every input and output
/// once, in the order first seen.
pub(crate) fn union(all: &[Arc<Ports>]) -> Ports {
    let mut out = Ports::default();
    for ports in all {
        for path in &ports.inputs {
            if !out.inputs.contains(path) {
                out.inputs.push(path.clone());
            }
        }
        for name in &ports.outputs {
            if !out.outputs.contains(name) {
                out.outputs.push(name.clone());
            }
        }
        for (name, fields) in &ports.fields {
            let known = out.fields.entry(name.clone());
            known.or_insert_with(|| fields.clone());
        }
        for (name, fields) in &ports.items {
            let known = out.items.entry(name.clone());
            known.or_insert_with(|| fields.clone());
        }
        for (name, ty) in &ports.types {
            out.types.entry(name.clone()).or_insert_with(|| ty.clone());
        }
        for (name, ty) in &ports.field_types {
            out.field_types
                .entry(name.clone())
                .or_insert_with(|| ty.clone());
        }
        for (name, types) in &ports.item_types {
            out.item_types
                .entry(name.clone())
                .or_insert_with(|| types.clone());
        }
        for (name, n) in &ports.item_max {
            let most = out.item_max.entry(name.clone()).or_insert(*n);
            *most = (*most).max(*n);
        }
    }
    out
}
