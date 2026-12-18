//! Blocks implemented by a library resource (`blocks:` in a library file):
//! `implementation: {resource: <label>@<version>, output: {…}}`. The
//! resource is expanded as in a stream, after one step per field it reads
//! (the block's input of that name, `event.input.<field>`), and its steps
//! are lowered to the nodes of a composite `kind: Block`. A value reference
//! in a step's settings (`features.amount`) becomes the template the engine
//! binds an input to (`${nodes.features.amount}`), since a block's nodes
//! are not bound by contract.

use std::collections::BTreeSet;

use decyra_model::Code;
use decyra_model::pipeline::{Node, OnError};
use decyra_model::steps::{ROOTS, Step, split_reference};
use serde_json::{Map, Value, json};

use crate::emit::{OUT_DIR, Writer};
use crate::expand::{Ctx, Expander};
use crate::fields::Problems;
use crate::out_stream::{Env, Scripts};
use crate::server::Named;

/// The script of a block input step: `decyra-input-<field>`.
const INPUT: &str = "decyra-input-";
/// Settings that name things other than values (as `crate::reads`), and
/// `fields`: the names a step reads from a file or record (`data`, `onnx`),
/// which may be a value's name too (a value is written as a template there).
const NOT_BOUND: [&str; 13] = [
    "name",
    "fields",
    "scriptRef",
    "datasourceRef",
    "schemaRef",
    "source",
    "file",
    "files",
    "dir",
    "model",
    "packages",
    "rules",
    "lists",
];

/// Writes every block of the library; `known` are the `name@version` of
/// the solution's other blocks (a resource step may not call one).
pub(crate) fn write(
    env: &Env,
    known: &[String],
    w: &mut Writer,
    scripts: &mut Scripts,
    p: &mut Problems,
) {
    for block in &env.lib.blocks {
        if let Some(spec) = one(block, env, known, w, scripts, p) {
            let file = format!("{OUT_DIR}/blocks.yaml");
            w.whole(&file, "Block", &block.name, &spec, &block.src);
        }
    }
}

fn one(
    block: &Named,
    env: &Env,
    known: &[String],
    w: &mut Writer,
    scripts: &mut Scripts,
    p: &mut Problems,
) -> Option<Value> {
    let mut spec = block.value.as_object().cloned().unwrap_or_default();
    let implementation = spec.remove("implementation").unwrap_or(Value::Null);
    let found = implementation_of(&implementation);
    let Some((label, version, output)) = found else {
        let message = format!(
            "block '{}': expected `implementation: {{resource: <label>@<version>, output: …}}`",
            block.name
        );
        p.push(block.src.problem(Code::Authoring, message));
        return None;
    };
    let steps = expand(block, env, label, version, w, scripts, p)?;
    let blocks: Vec<&String> = known.iter().collect();
    let nodes = match decyra_model::steps::lower_steps(steps, &blocks) {
        Ok(nodes) => nodes,
        Err(problems) => {
            for message in problems {
                let message = format!("block '{}': {message}", block.name);
                p.push(block.src.problem(Code::Authoring, message));
            }
            return None;
        }
    };
    let nodes = bound(nodes, block, p)?;
    spec.insert(
        "implementation".into(),
        json!({"composite": {"nodes": nodes, "output": output}}),
    );
    Some(Value::Object(spec))
}

/// `{resource: <label>@<version>, output}`.
fn implementation_of(value: &Value) -> Option<(&str, &str, Value)> {
    let keys = value.as_object()?.keys();
    if keys
        .into_iter()
        .any(|k| !matches!(k.as_str(), "resource" | "output"))
    {
        return None;
    }
    let (label, version) = value.get("resource")?.as_str()?.split_once('@')?;
    let output = value.get("output").cloned().unwrap_or(Value::Null);
    Some((label, version, output))
}

/// `name@version` of every block of the solution: its documents of
/// today's form and the library's.
pub(crate) fn known(parsed: &crate::compile::Parsed) -> Vec<String> {
    let documents = crate::overview::documents(parsed);
    let written = (documents.iter())
        .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("Block"))
        .map(|doc| (doc.pointer("/metadata/name"), doc.pointer("/spec/version")));
    let library = (parsed.library.blocks.iter()).map(|b| (Some(&b.name), b.value.get("version")));
    let pairs: Vec<(Option<String>, Option<String>)> = written
        .map(|(n, v)| {
            (
                n.and_then(Value::as_str).map(str::to_owned),
                v.and_then(Value::as_str).map(str::to_owned),
            )
        })
        .chain(library.map(|(n, v)| (n.cloned(), v.and_then(Value::as_str).map(str::to_owned))))
        .collect();
    (pairs.into_iter())
        .filter_map(|(name, version)| Some(format!("{}@{}", name?, version?)))
        .collect()
}

/// The resource's steps after one input step per field it reads.
fn expand(
    block: &Named,
    env: &Env,
    label: &str,
    version: &str,
    w: &mut Writer,
    scripts: &mut Scripts,
    p: &mut Problems,
) -> Option<Vec<Step>> {
    let mut x = Expander::new(env.lib, env.server, env.root, &block.name);
    let top = Ctx::default();
    let reads = (env.lib.find(label, Some(version)).ok())
        .and_then(|r| r.reads.clone())
        .unwrap_or_default();
    for read in reads.iter().filter(|r| !ROOTS.contains(&r.as_str())) {
        let script = format!("{INPUT}{read}");
        let file = format!("{OUT_DIR}/inputs/{read}.rhai");
        w.text(&file, &format!("event.input.{read}\n"));
        scripts
            .entry(script.clone())
            .or_insert((file, block.src.clone()));
        let body = Map::from_iter([
            ("name".into(), json!(read)),
            ("scriptRef".into(), json!(script)),
        ]);
        x.emit("rhai", body, &block.src, &top, None);
    }
    x.resource(label, Some(version), None, &block.src, &top);
    let failed = !x.problems.is_empty();
    p.extend(std::mem::take(&mut x.problems));
    for (name, found) in std::mem::take(&mut x.scripts) {
        scripts.entry(name).or_insert(found);
    }
    if failed {
        return None;
    }
    let steps = (x.out.iter())
        .map(|f| serde_json::from_value::<Step>(json!({ &f.block: f.body })))
        .collect::<Result<Vec<_>, _>>();
    let message = |e: serde_json::Error| format!("block '{}': {e}", block.name);
    steps
        .map_err(|e| p.push(block.src.problem(Code::Authoring, message(e))))
        .ok()
}

/// The nodes as JSON, value references bound as templates; a call of
/// another block of the solution is refused (its inputs are bound by
/// contract only in a pipeline).
fn bound(nodes: Vec<Node>, block: &Named, p: &mut Problems) -> Option<Vec<Value>> {
    let mut earlier: BTreeSet<String> = ROOTS.iter().map(|r| (*r).to_owned()).collect();
    let mut out = Vec::new();
    for mut node in nodes {
        // Parts are a pipeline's sections; a block has none.
        node.part = None;
        if node.kind == "block" {
            let message = format!(
                "block '{}': step '{}' calls another block; a block implemented by a resource calls built-in blocks, plugins and scripts only",
                block.name, node.id
            );
            p.push(block.src.problem(Code::Authoring, message));
            return None;
        }
        if !matches!(node.kind.split('@').next(), Some("rhai" | "respond")) {
            let settings = node.config.iter_mut();
            for (_, value) in settings.filter(|(k, _)| !NOT_BOUND.contains(&k.as_str())) {
                bind(value, &earlier);
            }
        }
        earlier.insert(node.id.clone());
        out.push(node_json(node));
    }
    Some(out)
}

/// A node as the block document writes it: its settings beside the fields
/// it sets.
fn node_json(node: Node) -> Value {
    let mut out = Map::from_iter([
        ("id".into(), json!(node.id)),
        ("type".into(), json!(node.kind)),
    ]);
    if !node.depends_on.is_empty() {
        out.insert("dependsOn".into(), json!(node.depends_on));
    }
    let on_error = match node.on_error {
        OnError::Fail => None,
        OnError::Skip => Some(json!("skip")),
        OnError::Fallback(value) => Some(json!({"fallback": value})),
    };
    let fields = [
        ("when", node.when.map(Value::String)),
        ("timeoutMs", node.timeout_ms.map(Value::from)),
        ("onError", on_error),
        ("authoredAt", node.authored_at.map(Value::String)),
    ];
    out.extend(
        fields
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?))),
    );
    out.extend(node.config);
    Value::Object(out)
}

/// A reference (or list of references) to an earlier value → its template.
fn bind(value: &mut Value, earlier: &BTreeSet<String>) {
    match value {
        Value::String(text) if !text.contains("${") => {
            if let Some((root, _)) =
                split_reference(text).filter(|(root, _)| earlier.contains(*root))
            {
                let prefix = if ROOTS.contains(&root) { "" } else { "nodes." };
                *text = format!("${{{prefix}{text}}}");
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| bind(item, earlier)),
        _ => {}
    }
}
