//! The blocks scripts call by name (`blocks` of a `kind: Script`),
//! compiled once per revision like steps and handed to the script engine:
//! native blocks, and scripts with their own data (`script_unit.rs`).

use std::collections::BTreeMap;

use decyra_model::script::ScriptBlock;
use decyra_sdk::{Callable, CompileCx};

use crate::plan::Cx;
use crate::script_unit::{self, RHAI};

pub(crate) fn definitions<'a>(cx: &'a Cx<'_>) -> Vec<(&'a str, &'a str, &'a decyra_sdk::Config)> {
    cx.bundle
        .scripts
        .values()
        .flat_map(|s| &s.spec.blocks)
        .flat_map(|(name, block)| {
            block
                .iter()
                .map(move |(kind, cfg)| (name.as_str(), kind.as_str(), cfg))
        })
        .collect()
}

/// Compiles every script block into the revision's engine; the problems,
/// one per block that does not compile, and cycles between script blocks.
pub(crate) fn compile(cx: &Cx) -> Vec<String> {
    let mut callables = Vec::new();
    let mut calls = BTreeMap::new();
    let mut problems = Vec::new();
    for (script, resource) in &cx.bundle.scripts {
        for (name, block) in &resource.spec.blocks {
            match callable(cx, block) {
                Ok((callable, called)) => {
                    callables.push((name.clone(), callable));
                    calls.insert(name.clone(), called);
                }
                Err(e) => problems.push(format!("script '{script}': block '{name}': {e}")),
            }
        }
    }
    problems.extend(script_unit::cycles(&calls));
    if let Err(e) = cx.scripts.set_callables(callables) {
        problems.push(e);
    }
    problems
}

/// The compiled block and the block names its code calls literally: a
/// script's source, or what a native block compiled (e.g. a formula's
/// `BLOCK`, which becomes `run_block`).
fn callable(cx: &Cx, block: &ScriptBlock) -> Result<(Callable, Vec<String>), String> {
    let source = |name: &str| cx.bundle.script_source(name);
    let files = |path: &str| cx.bundle.bytes(path);
    let paths = || {
        let (texts, binaries) = (cx.bundle.files.keys(), cx.bundle.binaries.keys());
        texts.chain(binaries).map(String::as_str).collect()
    };
    let blocks = |name: &str| ports(cx, name);
    let list = || definitions(cx);
    let mut module_cx = CompileCx::new(cx.scripts, cx.connections, &source, &files)
        .with_paths(&paths)
        .with_definitions(&list)
        .with_blocks(&blocks);
    let (kind, config) = block.iter().next().ok_or("no block type")?;
    if kind == RHAI {
        let unit = script_unit::compile(config, &module_cx, cx.bundle)?;
        let script = config.get("scriptRef").and_then(|s| s.as_str());
        let source = script.and_then(source).unwrap_or_default();
        let called = script_unit::called(source).map(str::to_owned).collect();
        return Ok((Callable::Script(unit), called));
    }
    let node_type = (cx.registry.node_type(kind))
        .ok_or_else(|| format!("no module provides block '{kind}'"))?;
    let node = node_type.compile(config, &mut module_cx)?;
    let sources = module_cx.take_sources();
    let called = (sources.iter())
        .flat_map(|source| script_unit::called(source))
        .map(str::to_owned)
        .collect();
    Ok((Callable::Node(node), called))
}

/// What the script block `name` of the bundle reads and gives
/// (`NodeType::ports`), for a caller that binds it by name; a script block
/// does not tell.
pub(crate) fn ports(cx: &Cx, name: &str) -> Result<Option<decyra_sdk::Ports>, String> {
    let mut blocks = cx.bundle.scripts.values().map(|r| &r.spec.blocks);
    let block = (blocks.find_map(|b| b.get(name)))
        .ok_or_else(|| format!("block '{name}': the bundle declares no such block"))?;
    let (kind, config) = block.iter().next().ok_or("no block type")?;
    if kind == RHAI {
        return Ok(None);
    }
    let node_type = (cx.registry.node_type(kind))
        .ok_or_else(|| format!("no module provides block '{kind}'"))?;
    let source = |name: &str| cx.bundle.script_source(name);
    let files = |path: &str| cx.bundle.bytes(path);
    let mut module_cx = CompileCx::new(cx.scripts, cx.connections, &source, &files);
    node_type.ports(config, &mut module_cx)
}
