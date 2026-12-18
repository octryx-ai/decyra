//! The writes to a `readOnly` datasource that are known at load: the
//! built-in blocks that write, with the setting naming their datasource,
//! and a `cache` held in it. Any other write fails when it is tried.

use decyra_model::Bundle;
use decyra_model::block::Implementation;
use decyra_model::datasource::Access;
use decyra_model::pipeline::Node;
use serde_json::Value;

/// One problem per known write to a `readOnly` datasource of `bundle`.
#[must_use]
pub fn writers(bundle: &Bundle) -> Vec<String> {
    let read_only = |name: &str| {
        (bundle.datasources.get(name)).is_some_and(|d| d.spec.access == Access::ReadOnly)
    };
    let mut problems = Vec::new();
    for (name, datasource) in &bundle.datasources {
        let cache = datasource.spec.cache.as_ref();
        if let Some(cache) = cache.filter(|c| read_only(&c.datasource_ref)) {
            problems.push(format!(
                "datasource '{name}': its cache '{}' is readOnly",
                cache.datasource_ref
            ));
        }
    }
    for (pipeline, resource) in &bundle.pipelines {
        visit(bundle, pipeline, &resource.spec.nodes, &mut |at, node| {
            for target in targets(node).into_iter().filter(|t| read_only(t)) {
                problems.push(format!(
                    "{at}: step '{}' ({}) writes to datasource '{target}', which is readOnly",
                    node.id, node.kind
                ));
            }
        });
    }
    problems
}

/// Calls `found` for every node of `nodes`, also inside composite blocks.
fn visit(bundle: &Bundle, at: &str, nodes: &[Node], found: &mut dyn FnMut(&str, &Node)) {
    for node in nodes {
        found(at, node);
        let key = (node.kind == "block")
            .then(|| node.config.get("block").and_then(Value::as_str))
            .flatten();
        let block = key.and_then(|key| Some((key, bundle.blocks.get(key)?)));
        if let Some((key, block)) = block
            && let Implementation::Composite { nodes, .. } = &block.spec.implementation
        {
            visit(bundle, &format!("{at} (block {key})"), nodes, found);
        }
    }
}

/// Built-in blocks that write to the datasource of their `datasourceRef`.
const WRITERS: &[&str] = &[
    "write",
    "update",
    "modify",
    "take",
    "lease",
    "release",
    "profile_pending_add",
    "profile_pending_take",
    "publish",
    "clickhouse_insert",
    "clickhouse_exec",
    "file_write",
    "redis_counter",
    "redis_claim",
    "redis_mark",
    "redis_due",
];

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// The datasources `node` writes to, as far as its settings say.
fn targets(node: &Node) -> Vec<&str> {
    let config = &node.config;
    let own = text(config.get("datasourceRef"));
    let found = match node.kind.split('@').next().unwrap_or_default() {
        kind if WRITERS.contains(&kind) => vec![own],
        "redis_hash" if text(config.get("op")) != Some("get") => vec![own],
        "profile_update" => {
            let quarantine = config.get("quarantine");
            vec![own, text(quarantine.and_then(|q| q.get("datasourceRef")))]
        }
        "sql" if config.get("write") == Some(&Value::Bool(true)) => {
            vec![text(config.get("connection"))]
        }
        "reference_publish" => vec![text(config.get("source"))],
        _ => Vec::new(),
    };
    found.into_iter().flatten().collect()
}
