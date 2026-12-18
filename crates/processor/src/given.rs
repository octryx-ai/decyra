//! A test case's `given` values in a copy of the bundle: each given step
//! becomes a `data` step reading its value (it does not run, it keeps its
//! place); a given null is a step without a value.

use anyhow::Result;
use decyra_model::Bundle;
use decyra_model::pipeline::{Node, OnError};
use serde_json::{Map, Value};

/// Where given values live in the changed bundle; a dot path never comes
/// from a bundle folder (dot entries are skipped when reading it).
const GIVEN: &str = ".given/";

/// What `with_given` refuses: a pipeline the bundle lacks, a given name
/// that is no step of it.
pub(crate) fn check_given(
    bundle: &Bundle,
    pipeline: &str,
    given: &Map<String, Value>,
) -> Result<()> {
    let resource = (bundle.pipelines.get(pipeline))
        .ok_or_else(|| anyhow::anyhow!("no pipeline '{pipeline}'"))?;
    match given
        .keys()
        .find(|name| !resource.spec.nodes.iter().any(|n| &&n.id == name))
    {
        Some(name) => Err(anyhow::anyhow!(
            "given '{name}': the pipeline has no such step"
        )),
        None => Ok(()),
    }
}

/// A copy of the bundle in which each given step yields its given value
/// (a `data` node reading it) instead of running.
pub(crate) fn with_given(
    bundle: &Bundle,
    pipeline: &str,
    given: &Map<String, Value>,
) -> Result<Bundle> {
    let mut changed = bundle.clone();
    let resource = (changed.pipelines.get_mut(pipeline))
        .ok_or_else(|| anyhow::anyhow!("no pipeline '{pipeline}'"))?;
    for (name, value) in given {
        let node = (resource.spec.nodes.iter_mut())
            .find(|n| &n.id == name)
            .ok_or_else(|| anyhow::anyhow!("given '{name}': the pipeline has no such step"))?;
        let file = format!("{GIVEN}{name}.json");
        changed.files.insert(file.clone(), value.to_string());
        *node = given_node(node, file);
        // A given null is a step without a value, as a skipped one: it does not run.
        let skipped = value.is_null().then(|| "false".to_owned());
        node.when.clone_from(&skipped);
        // A step pipeline compiles from its steps; give it the data block.
        if let Some(step) = resource
            .spec
            .steps
            .iter_mut()
            .find(|s| s.value_name() == name)
        {
            step.block = "data".into();
            step.args.clone_from(&node.config);
            (step.when, step.on_error) = (skipped, None);
        }
    }
    Ok(changed)
}

/// The node reading `file` instead of doing its work; it keeps its place.
fn given_node(node: &Node, file: String) -> Node {
    Node {
        id: node.id.clone(),
        kind: "data".into(),
        depends_on: node.depends_on.clone(),
        when: None,
        timeout_ms: None,
        part: node.part.clone(),
        on_error: OnError::Fail,
        authored_at: node.authored_at.clone(),
        config: Map::from_iter([("file".to_owned(), Value::String(file))]),
    }
}

/// True for a node a test case gave the value of.
pub(crate) fn is_given(node: &Node) -> bool {
    (node.config.get("file").and_then(Value::as_str)).is_some_and(|f| f.starts_with(GIVEN))
}
