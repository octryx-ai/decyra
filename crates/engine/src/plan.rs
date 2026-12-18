//! Compiles a pipeline spec into an immutable, validated plan.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use decyra_model::Bundle;
use decyra_model::pipeline::{Node, PipelineSpec};
use decyra_sdk::{Connections, Registry, Scripts, referenced_nodes};
use petgraph::algo::toposort;
use petgraph::graph::DiGraph;

use crate::compile::{RESPOND, compile_node};
use crate::node::CompiledNode;

pub struct Plan {
    pub name: String,
    pub(crate) nodes: Vec<CompiledNode>,
    pub(crate) respond: Option<usize>,
    /// Nodes that must finish before the response: `respond` and its ancestors.
    pub(crate) sync: Vec<bool>,
    pub(crate) timeout: Duration,
    pub(crate) background_timeout: Duration,
    pub(crate) scripts: Arc<Scripts>,
    pub(crate) observer: Option<Arc<dyn crate::NodeObserver>>,
    /// Gauge families each successful run replaces (`replaceGauges`).
    pub(crate) replace_gauges: Vec<String>,
    /// The node ids as record fields (`nodes`, `timings` in scripts), built
    /// once; `slots[i]` is the field of node `i`.
    pub(crate) fields: Arc<decyra_sdk::Fields>,
    pub(crate) slots: Vec<usize>,
    /// A step pipeline: what each step's check resolved (types, slots).
    pub(crate) layout: Vec<decyra_model::steps::StepLayout>,
}

impl Plan {
    /// The pipeline's `timeoutMs`: how long its answer may take.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// For a step pipeline, per step: its contract, value type and inputs
    /// bound to slots (empty for node pipelines).
    pub fn steps(&self) -> &[decyra_model::steps::StepLayout] {
        &self.layout
    }

    /// True when nodes run after the response and need a background slot.
    pub fn has_background(&self) -> bool {
        self.sync.iter().any(|sync| !sync)
    }
}

pub(crate) struct Cx<'a> {
    pub bundle: &'a Bundle,
    pub blocks: &'a crate::block::Blocks,
    pub scripts: &'a Arc<Scripts>,
    pub connections: &'a Connections,
    pub registry: &'a Registry,
    pub observer: Option<Arc<dyn crate::NodeObserver>>,
}

pub(crate) fn compile(name: &str, spec: &PipelineSpec, cx: &Cx) -> Result<Plan, Vec<String>> {
    check_parts(spec)?;
    let index = index_nodes(&spec.nodes)?;
    let deps = resolve_deps(&spec.nodes, &index)?;
    check_acyclic(&spec.nodes, &deps)?;
    let ancestors = ancestors(&deps);
    let respond = find_respond(&spec.nodes)?;
    crate::metric::check_replace(&spec.replace_gauges, cx.bundle).map_err(|e| vec![e])?;
    let mut errors = crate::node_names::check(cx.scripts, spec.nodes.iter().map(|n| n.id.as_str()));
    let mut nodes = Vec::with_capacity(spec.nodes.len());
    for (i, node) in spec.nodes.iter().enumerate() {
        match compile_node(node, deps[i].clone(), cx) {
            Ok((compiled, sources)) => {
                check_references(node, &sources, &ancestors[i], &index, &mut errors);
                nodes.push(compiled);
            }
            Err(message) => errors.push(format!("node '{}': {message}", node.id)),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    link_dependents(&mut nodes);
    let sync = (0..nodes.len())
        .map(|i| respond.is_none_or(|r| r == i || ancestors[r].contains(&i)))
        .collect();
    let (fields, slots) = node_fields(&nodes);
    Ok(Plan {
        name: name.to_owned(),
        nodes,
        respond,
        sync,
        timeout: Duration::from_millis(spec.timeout_ms),
        background_timeout: Duration::from_millis(spec.background_timeout_ms),
        scripts: cx.scripts.clone(),
        observer: cx.observer.clone(),
        replace_gauges: spec.replace_gauges.clone(),
        fields,
        slots,
        layout: Vec::new(),
    })
}

/// Each node lists the nodes that depend on it.
fn link_dependents(nodes: &mut [CompiledNode]) {
    for i in 0..nodes.len() {
        for dep in nodes[i].deps.clone() {
            nodes[dep].dependents.push(i);
        }
    }
}

/// The node ids as record fields and each node's slot.
fn node_fields(nodes: &[CompiledNode]) -> (Arc<decyra_sdk::Fields>, Vec<usize>) {
    let fields = decyra_sdk::Fields::new(nodes.iter().map(|n| n.id.as_str()));
    let slots = (nodes.iter())
        .map(|n| fields.slot(&n.id).unwrap_or_default())
        .collect();
    (fields, slots)
}

/// Part names are unique; a node names a declared part.
fn check_parts(spec: &PipelineSpec) -> Result<(), Vec<String>> {
    let mut names = BTreeSet::new();
    let mut errors: Vec<String> = spec
        .parts
        .iter()
        .filter(|part| !names.insert(part.name.as_str()))
        .map(|part| format!("part '{}' is declared twice", part.name))
        .collect();
    for node in &spec.nodes {
        if let Some(part) = node.part.as_deref().filter(|p| !names.contains(p)) {
            errors.push(format!("node '{}' names undeclared part '{part}'", node.id));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn index_nodes(nodes: &[Node]) -> Result<HashMap<&str, usize>, Vec<String>> {
    let mut index = HashMap::new();
    let mut errors = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let valid = node.id.starts_with(|c: char| c.is_ascii_lowercase())
            && node
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !valid {
            errors.push(format!("node id '{}' must match [a-z][a-z0-9_]*", node.id));
        } else if index.insert(node.id.as_str(), i).is_some() {
            errors.push(format!("node id '{}' is used twice", node.id));
        }
    }
    if errors.is_empty() {
        Ok(index)
    } else {
        Err(errors)
    }
}

fn resolve_deps(
    nodes: &[Node],
    index: &HashMap<&str, usize>,
) -> Result<Vec<Vec<usize>>, Vec<String>> {
    let mut errors = Vec::new();
    let deps = nodes
        .iter()
        .map(|node| {
            node.depends_on
                .iter()
                .filter_map(|dep| {
                    let found = index.get(dep.as_str()).copied();
                    if found.is_none() {
                        errors.push(format!(
                            "node '{}' depends on unknown node '{dep}'",
                            node.id
                        ));
                    }
                    found
                })
                .collect()
        })
        .collect();
    if errors.is_empty() {
        Ok(deps)
    } else {
        Err(errors)
    }
}

fn check_acyclic(nodes: &[Node], deps: &[Vec<usize>]) -> Result<(), Vec<String>> {
    let mut graph = DiGraph::<(), ()>::new();
    let ids: Vec<_> = nodes.iter().map(|_| graph.add_node(())).collect();
    for (i, node_deps) in deps.iter().enumerate() {
        for dep in node_deps {
            graph.add_edge(ids[*dep], ids[i], ());
        }
    }
    toposort(&graph, None).map(|_| ()).map_err(|cycle| {
        vec![format!(
            "node '{}' is part of a cycle",
            nodes[cycle.node_id().index()].id
        )]
    })
}

/// Transitive dependencies of every node (graph is acyclic).
fn ancestors(deps: &[Vec<usize>]) -> Vec<BTreeSet<usize>> {
    fn visit(
        i: usize,
        deps: &[Vec<usize>],
        memo: &mut [Option<BTreeSet<usize>>],
    ) -> BTreeSet<usize> {
        if let Some(known) = &memo[i] {
            return known.clone();
        }
        let mut set = BTreeSet::new();
        for &dep in &deps[i] {
            set.insert(dep);
            set.extend(visit(dep, deps, memo));
        }
        memo[i] = Some(set.clone());
        set
    }
    let mut memo = vec![None; deps.len()];
    (0..deps.len()).map(|i| visit(i, deps, &mut memo)).collect()
}

fn find_respond(nodes: &[Node]) -> Result<Option<usize>, Vec<String>> {
    let responds: Vec<usize> = (0..nodes.len())
        .filter(|&i| nodes[i].kind == RESPOND)
        .collect();
    match responds.as_slice() {
        [] => Ok(None),
        [single] if nodes[*single].when.is_some() => {
            Err(vec!["a respond node cannot have 'when'".into()])
        }
        [single] => Ok(Some(*single)),
        _ => Err(vec!["a pipeline can have at most one respond node".into()]),
    }
}

/// Expressions may only read nodes that are guaranteed to have run.
fn check_references(
    node: &Node,
    sources: &[String],
    ancestors: &BTreeSet<usize>,
    index: &HashMap<&str, usize>,
    errors: &mut Vec<String>,
) {
    for source in node.when.iter().chain(sources) {
        for id in referenced_nodes(source) {
            if !index.get(id).is_some_and(|i| ancestors.contains(i)) {
                errors.push(format!(
                    "node '{}' reads nodes.{id}, which is not one of its dependencies",
                    node.id
                ));
            }
        }
    }
}
