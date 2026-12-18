//! Step pipelines against the block contracts: the contracts come from the
//! built-in node types, the registry (modules, plugins) and the bundle's
//! blocks; `decyra_model::steps::check` checks types and resolves slots;
//! here each step's inputs are bound into its node's config as templates
//! reading their slots.

use decyra_model::contract::Contract;
use decyra_model::pipeline::{Node, PipelineSpec};
use decyra_model::steps::{Slot, Step, StepLayout, version_fits};
use decyra_model::{Diagnostic, Resource};
use serde_json::{Map, Value};

use crate::plan::Cx;

/// The pipeline with its step nodes bound, and what the check resolved;
/// a node pipeline passes as it is.
pub(crate) fn prepare(
    resource: &Resource<PipelineSpec>,
    cx: &Cx,
) -> Result<(PipelineSpec, Vec<StepLayout>), Vec<Diagnostic>> {
    let spec = &resource.spec;
    // Steps that did not lower (e.g. a bad value name) have no nodes; the load reported why.
    if spec.steps.is_empty() || spec.nodes.len() != spec.steps.len() {
        return Ok((spec.clone(), Vec::new()));
    }
    let lookup = |i: usize, step: &Step| contract(step, &spec.nodes[i], cx);
    let layout = decyra_model::steps::check(cx.bundle, resource, &lookup)?;
    let mut bound = spec.clone();
    for ((node, step), resolved) in bound.nodes.iter_mut().zip(&spec.steps).zip(&layout) {
        bind(node, bundle_block(step, node), resolved, &layout);
    }
    Ok((bound, layout))
}

/// The contract of a step: a bundle block (its node is a `block` node),
/// else a built-in node type, a registered block or node type.
fn contract(step: &Step, node: &Node, cx: &Cx) -> Result<Contract, String> {
    if bundle_block(step, node) {
        let key = node
            .config
            .get("block")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let block = cx
            .bundle
            .blocks
            .get(key)
            .ok_or_else(|| format!("block '{key}' not found"))?;
        return Ok(Contract::of_block(step.block_name(), &block.spec));
    }
    let name = step.block_name();
    let found = (crate::compile::builtin_schemas().get(name))
        .map(|schema| Contract::from_config_schema(name, "1.0.0", schema))
        .or_else(|| cx.registry.contract(name))
        .ok_or_else(|| unknown(name, cx))?;
    match step.version() {
        Some(want) if !version_fits(want, &found.version) => Err(format!(
            "block '{name}' has version {}, the step asks for @{want}",
            found.version
        )),
        _ => Ok(found),
    }
}

/// The contracts of every block a step may call: the built-in node types
/// and what the registry holds, by name.
pub fn contracts(registry: &decyra_sdk::Registry) -> Vec<Contract> {
    let builtin = crate::compile::builtin_schemas();
    let mut all: Vec<Contract> = (builtin.iter())
        .map(|(name, schema)| Contract::from_config_schema(name, "1.0.0", schema))
        .chain(
            registry
                .contracts()
                .into_iter()
                .filter(|c| !builtin.contains_key(&c.name)),
        )
        .collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// The JSON Schema of a bundle document with every block's step form.
pub fn bundle_schema(registry: &decyra_sdk::Registry) -> Value {
    decyra_model::schema::bundle_schema(&contracts(registry))
}

/// A step calling a block of the bundle (lowered to a `block` node), not
/// the `block` node type itself.
fn bundle_block(step: &Step, node: &Node) -> bool {
    node.kind == "block" && step.block_name() != "block"
}

fn unknown(name: &str, cx: &Cx) -> String {
    let mut known: Vec<String> = (crate::compile::builtin_schemas().keys().cloned())
        .chain(cx.registry.contracts().into_iter().map(|c| c.name))
        .chain(
            cx.bundle
                .blocks
                .keys()
                .map(|k| k.split('@').next().unwrap_or(k).to_owned()),
        )
        .collect();
    known.sort_unstable();
    known.dedup();
    format!("expected a block of [{}], found '{name}'", known.join(", "))
}

/// Inputs become templates reading their slots; a bundle block's node gets
/// its inputs under `input` and its parameters under `settings`.
fn bind(node: &mut Node, bundle_block: bool, step: &StepLayout, layout: &[StepLayout]) {
    let one = |slot: &Slot| Value::String(format!("${{{}}}", slot.expression(layout)));
    let template = |binding: &decyra_model::steps::Binding| match binding.list.as_slice() {
        [] => one(&binding.slot),
        slots => Value::Array(slots.iter().map(one).collect()),
    };
    if !bundle_block {
        for binding in &step.inputs {
            node.config.insert(binding.input.clone(), template(binding));
        }
        return;
    }
    let mut input = Map::new();
    let mut settings = Map::new();
    for (key, value) in std::mem::take(&mut node.config) {
        if step.contract.params.contains_key(&key) {
            settings.insert(key, value);
        } else if key == "block" {
            node.config.insert(key, value);
        }
    }
    for binding in &step.inputs {
        input.insert(binding.input.clone(), template(binding));
    }
    node.config.insert("input".into(), Value::Object(input));
    node.config
        .insert("settings".into(), Value::Object(settings));
}
