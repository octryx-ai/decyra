//! A script as a script block: `{rhai: {scriptRef, data, settings}}` in
//! `blocks` of a `kind: Script`. The data entries are `data` steps with a
//! name (same file, `fields` and `schema` semantics, pointer files
//! included), loaded once per revision and seen only by this block as
//! `nodes.<name>`.

use std::collections::{BTreeMap, BTreeSet};

use decyra_model::Bundle;
use decyra_sdk::{CompileCx, Config, ScriptUnit, parse_config};
use petgraph::algo::toposort;
use petgraph::graph::DiGraph;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::compile::{DataConfig, data};

/// The block kind of a script block that runs a script.
pub(crate) const RHAI: &str = "rhai";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct UnitConfig {
    script_ref: String,
    #[serde(default)]
    data: Vec<UnitData>,
    #[serde(default)]
    settings: Map<String, Value>,
}

/// A `data` step of the unit: `{name, file, fields?, schema?}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnitData {
    name: String,
    file: String,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    schema: bool,
}

/// The compiled unit of one script block.
pub(crate) fn compile(
    config: &Config,
    module_cx: &CompileCx,
    bundle: &Bundle,
) -> Result<ScriptUnit, String> {
    let config: UnitConfig = parse_config(config)?;
    let script = config.script_ref.as_str();
    let ast = module_cx.script(script)?;
    let source = bundle.script_source(script).unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut values = Vec::with_capacity(config.data.len());
    for entry in config.data {
        if !seen.insert(entry.name.clone()) {
            return Err(format!("data '{}' is declared twice", entry.name));
        }
        let step = DataConfig {
            file: entry.file,
            fields: entry.fields,
            schema: entry.schema,
        };
        values.push((entry.name, data(&step, module_cx)?));
    }
    let settings = Value::Object(config.settings);
    Ok(ScriptUnit::new(script, source, ast, values, &settings))
}

/// Script blocks that call each other in a cycle, as far as the calls name
/// them literally (`run_block("name", …)`, `block("name")`, a formula's
/// `BLOCK("name", …)`); a name built at run time meets the depth limit
/// instead. `calls`: the names each block calls.
pub(crate) fn cycles(calls: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut graph = DiGraph::<&str, ()>::new();
    let ids: BTreeMap<&str, _> = (calls.keys())
        .map(|name| (name.as_str(), graph.add_node(name.as_str())))
        .collect();
    for (name, called) in calls {
        for called in called {
            if let Some(&to) = ids.get(called.as_str()) {
                graph.add_edge(ids[name.as_str()], to, ());
            }
        }
    }
    match toposort(&graph, None) {
        Ok(_) => Vec::new(),
        Err(cycle) => vec![format!(
            "script block '{}' calls itself through script blocks (a cycle)",
            graph[cycle.node_id()]
        )],
    }
}

/// The literal block names `source` calls.
pub(crate) fn called(source: &str) -> impl Iterator<Item = &str> {
    source.match_indices("block(").filter_map(|(at, call)| {
        let before = source[..at].chars().next_back();
        let own_word = !before.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !own_word && !source[..at].ends_with("run_") {
            return None;
        }
        let rest = source[at + call.len()..].trim_start().strip_prefix('"')?;
        rest.split_once('"').map(|(name, _)| name)
    })
}
