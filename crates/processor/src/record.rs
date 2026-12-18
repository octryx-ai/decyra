//! What a simulation shows around the node outputs (the parts of the flow,
//! the input contract live traffic meets) and which flows it may run.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use decyra_sdk::Registry;
use serde_json::{Map, Value, json};

/// The declared parts with their nodes, in declaration order.
pub(crate) fn parts(spec: &decyra_model::pipeline::PipelineSpec) -> Value {
    let part = |p: &decyra_model::pipeline::Part| {
        let nodes: Vec<&str> = spec
            .nodes
            .iter()
            .filter(|n| n.part.as_deref() == Some(p.name.as_str()))
            .map(|n| n.id.as_str())
            .collect();
        json!({"name": p.name, "purpose": p.purpose, "nodes": nodes})
    };
    Value::Array(spec.parts.iter().map(part).collect())
}

/// The input contract of `meta.entrypoint`, else of the first entrypoint
/// that runs `pipeline` and has one (its own or via `inputRef`).
pub(crate) fn contract(
    bundle: &decyra_model::Bundle,
    pipeline: &str,
    meta: &Map<String, Value>,
    registry: &Registry,
) -> Result<Option<crate::contract::Contract>> {
    let named = meta.get("entrypoint").and_then(Value::as_str);
    let mut runs = bundle.entrypoints.iter().filter(|(name, e)| match named {
        Some(named) => name.as_str() == named,
        None => e.spec.pipeline_ref == pipeline,
    });
    let Some((name, input)) = runs.find_map(|(name, e)| Some((name, input_of(bundle, &e.spec)?)))
    else {
        return Ok(None);
    };
    let unrecorded = Arc::default();
    crate::contract::Contract::compile(name, input, registry, unrecorded)
        .map(Some)
        .map_err(|e| anyhow!(e))
}

/// The entrypoint's own contract, or the one its `inputRef` shares.
fn input_of<'a>(
    bundle: &'a decyra_model::Bundle,
    spec: &'a decyra_model::entrypoint::EntrypointSpec,
) -> Option<&'a decyra_model::entrypoint::InputContract> {
    let shared = spec
        .input_ref
        .as_ref()
        .and_then(|o| bundle.entrypoints.get(o));
    (spec.input.as_ref()).or_else(|| shared.and_then(|e| e.spec.input.as_ref()))
}

/// The code of a step the simulation refuses: its node type may act on the
/// outside past the datasources (`NodeType::simulatable`).
const SIMULATE_EFFECTS: &str = "simulate.node.effects";

/// Fails unless every node acts on the outside only through datasources.
pub(crate) fn refuse_effects(
    nodes: &[decyra_model::pipeline::Node],
    bundle: &decyra_model::Bundle,
    registry: &Registry,
) -> Result<()> {
    // The bundle's plugins are node types of its revision only.
    let registry = &*registry.for_bundle(bundle).map_err(|e| anyhow!(e))?;
    for node in nodes {
        // `metric` counts nothing here: a simulation runs without the host's metrics.
        let safe = match node.kind.as_str() {
            "rhai" | "respond" | "data" | "metric" => true,
            "block" => composite(node, bundle, registry).is_ok(),
            kind => registry.node_type(kind).is_some_and(|t| t.simulatable()),
        };
        if !safe {
            let message = format!(
                "node '{}' ({}) may act outside the datasources; it cannot be simulated",
                node.id, node.kind
            );
            let params = json!({"node": node.id, "kind": node.kind});
            let refused = crate::workbench::coded::Coded::new(SIMULATE_EFFECTS, params, message);
            return Err(anyhow::Error::new(refused));
        }
    }
    Ok(())
}

/// A block is as safe as the nodes of its flow (scripts and presets are).
fn composite(
    node: &decyra_model::pipeline::Node,
    bundle: &decyra_model::Bundle,
    registry: &Registry,
) -> Result<()> {
    let key = node
        .config
        .get("block")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match bundle.blocks.get(key).map(|b| &b.spec.implementation) {
        Some(decyra_model::block::Implementation::Composite { nodes, .. }) => {
            refuse_effects(nodes, bundle, registry)
        }
        _ => Ok(()),
    }
}
