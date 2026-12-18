//! The variable catalog of a flow: every value its input and its nodes put
//! out, with the business type from the contracts, and what each node hands
//! to a rule set under the name its rules read it (`ruleInput`). The rule
//! authoring side offers these to business users; the studio shows them.

use std::collections::HashMap;

use decyra_engine::Program;
use decyra_model::Bundle;
use decyra_model::pipeline::Node;
use decyra_sdk::{Connections, OutputsCx, Registry};
use serde_json::{Value, json};

/// The catalog of every pipeline, by name.
pub fn build(
    bundle: &Bundle,
    program: &Program,
    registry: &Registry,
    connections: &Connections,
) -> HashMap<String, Value> {
    bundle
        .pipelines
        .iter()
        .map(|(name, pipeline)| {
            let files = |path: &str| bundle.file(path);
            let cx = OutputsCx::new(connections, &files);
            let mut variables = inputs(bundle, name);
            for node in &pipeline.spec.nodes {
                variables.extend(outputs(node, program, registry, &cx));
            }
            let handed: Vec<Value> = (pipeline.spec.nodes.iter())
                .flat_map(|node| rule_inputs(node, registry, &variables))
                .collect();
            variables.extend(handed);
            (name.clone(), Value::Array(variables))
        })
        .collect()
}

/// The catalogs, once `merges` found nothing to refuse.
pub fn checked(
    bundle: &Bundle,
    program: &Program,
    registry: &Registry,
    connections: &Connections,
) -> anyhow::Result<HashMap<String, Value>> {
    merges(bundle, program, registry, connections).map_err(anyhow::Error::msg)?;
    Ok(build(bundle, program, registry, connections))
}

/// A `map` whose `merge` lists steps refuses a step whose value is no
/// record (a list or a single value): merging it fails on every run.
fn merges(
    bundle: &Bundle,
    program: &Program,
    registry: &Registry,
    connections: &Connections,
) -> Result<(), String> {
    let files = |path: &str| bundle.file(path);
    let cx = OutputsCx::new(connections, &files);
    for (name, pipeline) in &bundle.pipelines {
        let nodes = &pipeline.spec.nodes;
        for map in nodes.iter().filter(|n| n.kind == "map") {
            let Some(Value::Array(listed)) = map.config.get("merge") else {
                continue;
            };
            for step in listed.iter().filter_map(Value::as_str) {
                let step = step.trim_start_matches("${").trim_end_matches('}');
                let Some(node) = nodes.iter().find(|n| n.id == step) else {
                    continue;
                };
                let typed = match (node.kind == "block")
                    .then(|| node.config.get("block").and_then(Value::as_str))
                    .flatten()
                {
                    Some(key) => of_block(node, key, program),
                    None => of_type(node, registry, &cx),
                };
                let whole = typed.iter().find(|(path, ..)| path.is_empty());
                let kind = match whole {
                    Some((_, kind, _)) => kind.as_str(),
                    None if typed.iter().any(|(path, ..)| path.starts_with("N.")) => "list",
                    None => continue,
                };
                if !matches!(kind, "any" | "record" | "object" | "map") {
                    return Err(format!(
                        "pipeline '{name}': map '{}': merge '{step}' gives a {kind}, not a record",
                        map.id
                    ));
                }
            }
        }
    }
    Ok(())
}

/// `event.<field>` for each field of the input contracts that run `pipeline`.
fn inputs(bundle: &Bundle, pipeline: &str) -> Vec<Value> {
    let runs = |spec: &decyra_model::entrypoint::EntrypointSpec| {
        spec.pipeline_ref == pipeline || spec.tenant_pipelines.values().any(|p| p == pipeline)
    };
    let mut variables = Vec::new();
    for (name, entrypoint) in bundle.entrypoints.iter().filter(|(_, e)| runs(&e.spec)) {
        let fields = entrypoint.spec.input.iter().flat_map(|input| &input.fields);
        for (field, spec) in fields {
            variables.push(json!({
                "name": format!("event.{field}"), "type": spec.kind,
                "source": format!("input of {name}"),
            }));
        }
    }
    variables.sort_by_key(|v| v["name"].as_str().map(str::to_owned));
    variables.dedup();
    variables
}

/// `nodes.<id>…`: typed by a block's contract or the node type; otherwise
/// the whole output as `any`.
fn outputs(node: &Node, program: &Program, registry: &Registry, cx: &OutputsCx) -> Vec<Value> {
    let block = (node.kind == "block")
        .then(|| node.config.get("block").and_then(Value::as_str))
        .flatten();
    let typed = match block {
        Some(key) => of_block(node, key, program),
        None => of_type(node, registry, cx),
    };
    let source = block.map_or_else(|| node.kind.clone(), |key| format!("block {key}"));
    let variable = |path: &str, kind: &str, unit: Option<String>| {
        let name = if path.is_empty() {
            format!("nodes.{}", node.id)
        } else {
            format!("nodes.{}.{path}", node.id)
        };
        json!({"name": name, "type": kind, "unit": unit, "source": source, "part": node.part})
    };
    if typed.is_empty() {
        return vec![variable("", "any", None)];
    }
    typed
        .iter()
        .map(|(path, kind, unit)| variable(path, kind, unit.clone()))
        .collect()
}

type Typed = Vec<(String, String, Option<String>)>;

/// The outputs of a bundle block; with `each` a list of them.
fn of_block(node: &Node, key: &str, program: &Program) -> Typed {
    let each = node.config.contains_key("each");
    (program.block_outputs(key).into_iter().flatten())
        .map(|(name, field)| {
            let kind = format!("{:?}", field.kind).to_lowercase();
            let path = if each {
                format!("N.{name}")
            } else {
                name.clone()
            };
            (path, kind, field.unit.clone())
        })
        .collect()
}

/// What the node type lists, else what its contract declares.
fn of_type(node: &Node, registry: &Registry, cx: &OutputsCx) -> Typed {
    let listed: Typed = (registry.node_type(&node.kind).into_iter())
        .flat_map(|t| t.outputs(&node.config, cx))
        .map(|v| (v.path, v.kind, v.unit))
        .collect();
    if listed.is_empty() {
        declared(registry, &node.kind)
    } else {
        listed
    }
}

/// The outputs a block's contract declares (plugins, built-in blocks).
fn declared(registry: &Registry, kind: &str) -> Typed {
    (registry.contract(kind).into_iter())
        .flat_map(|c| c.outputs.into_iter())
        .map(|(name, port)| (name, port.kind.as_str().to_owned(), None))
        .collect()
}

/// What a node hands to a rule set (`NodeType::rule_inputs`): each value
/// under the name its rules read it, typed like what its template takes,
/// with `ruleInput` naming the node.
fn rule_inputs(node: &Node, registry: &Registry, known: &[Value]) -> Vec<Value> {
    let Some(kind) = registry.node_type(&node.kind) else {
        return Vec::new();
    };
    (kind.rule_inputs(&node.config).into_iter())
        .map(|(name, template)| {
            let (kind, unit) = typed_like(&template, known);
            let from = template
                .as_str()
                .map_or_else(|| template.to_string(), str::to_owned);
            json!({
                "name": name, "type": kind, "unit": unit, "part": node.part,
                "source": format!("rule input of {}: {from}", node.id), "ruleInput": node.id,
            })
        })
        .collect()
}

/// The type of what a template gives: one `${path}` is typed like that
/// catalog entry (`any` when the catalog has none); other text is `text`;
/// a fixed number, yes/no or list is one.
fn typed_like(template: &Value, known: &[Value]) -> (String, Value) {
    let plain = |kind: &str| (kind.to_owned(), Value::Null);
    match template {
        Value::String(text) => match reference(text) {
            Some(path) => known.iter().find(|v| v["name"] == path).map_or_else(
                || plain("any"),
                |v| {
                    (
                        v["type"].as_str().unwrap_or("any").to_owned(),
                        v["unit"].clone(),
                    )
                },
            ),
            None => plain("text"),
        },
        Value::Number(_) => plain("number"),
        Value::Bool(_) => plain("boolean"),
        Value::Array(_) => plain("list"),
        _ => plain("any"),
    }
}

/// `event.amount` of `"${event.amount}"`; `None` for any other text.
fn reference(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix("${")?.strip_suffix('}')?.trim();
    (!inner.is_empty() && !inner.contains(['$', '{', '}'])).then_some(inner)
}
