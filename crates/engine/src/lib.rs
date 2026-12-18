//! Pipeline engine: compiles a bundle's pipelines once into immutable plans
//! and executes them per event, with a response boundary at `respond`.

mod block;
mod block_run;
mod compile;
mod cpu;
mod error;
mod given;
mod metric;
mod node;
mod node_names;
mod observe;
mod output;
mod plan;
mod replace;
mod run;
mod script_blocks;
mod script_unit;
mod steps;
mod tenant_setting;
mod trace;

use std::collections::HashMap;
use std::sync::Arc;

use decyra_model::Bundle;
use decyra_sdk::{Connections, Registry, Scripts};

pub use block_run::BlockTestResult;
pub use compile::builtin_schemas;
pub use cpu::set_node_cpu;
pub use decyra_sdk::{Event, Response};
pub use error::{CompileError, ExecError};
pub use observe::NodeObserver;
pub use plan::Plan;
pub use replace::Series;
pub use run::{Background, Started, start, start_given};
pub use steps::{bundle_schema, contracts};
pub use trace::{Outcome, Simulated, Step, Traced, run_all, run_all_given, run_traced};

/// All compiled pipelines of one bundle revision.
pub struct Program {
    pipelines: HashMap<String, Arc<Plan>>,
    blocks: HashMap<String, Arc<block::CompiledBlock>>,
    scripts: Arc<Scripts>,
}

impl Program {
    /// Compiles every pipeline; `connections` must cover the bundle's
    /// datasources and `registry` every node type used.
    pub fn compile(
        bundle: &Bundle,
        connections: &Connections,
        registry: &Registry,
    ) -> Result<Self, CompileError> {
        Self::compile_observed(bundle, connections, registry, None)
    }

    /// As `compile`; every finished node of every execution is reported to
    /// `observer` (traceability: time per node).
    pub fn compile_observed(
        bundle: &Bundle,
        connections: &Connections,
        registry: &Registry,
        observer: Option<Arc<dyn NodeObserver>>,
    ) -> Result<Self, CompileError> {
        // The bundle's plugins add their blocks for this revision only.
        let registry = &*registry
            .for_bundle(bundle)
            .map_err(|problem| CompileError {
                problems: vec![problem],
                diagnostics: Vec::new(),
            })?;
        let scripts = Arc::new(scripts(bundle, registry));
        let blocks = block::Blocks::default();
        let cx = plan::Cx {
            bundle,
            blocks: &blocks,
            scripts: &scripts,
            connections,
            registry,
            observer,
        };
        // Every block, also unused ones: their tests and errors count.
        let mut problems: Vec<String> = (bundle.blocks.keys())
            .filter_map(|key| blocks.get(key, &cx).err())
            .collect();
        problems.extend(script_blocks::compile(&cx));
        let mut diagnostics = Vec::new();
        let pipelines = compile_pipelines(&cx, &mut problems, &mut diagnostics);
        problems.dedup();
        if problems.is_empty() {
            Ok(Self {
                pipelines,
                blocks: blocks.compiled(),
                scripts,
            })
        } else {
            Err(CompileError {
                problems,
                diagnostics,
            })
        }
    }

    pub fn pipeline(&self, name: &str) -> Option<Arc<Plan>> {
        self.pipelines.get(name).cloned()
    }

    /// The revision's script engine, with the bundle's scripts importable
    /// (e.g. for an entrypoint's fallback script).
    pub fn scripts(&self) -> &Arc<Scripts> {
        &self.scripts
    }

    /// The declared outputs of block `key` (presets: those of their block).
    pub fn block_outputs(
        &self,
        key: &str,
    ) -> Option<&std::collections::BTreeMap<String, decyra_model::block::Field>> {
        self.blocks.get(key).map(|b| &b.outputs)
    }

    /// Runs the tests of every block, ordered by block and test.
    pub async fn test_blocks(&self) -> Vec<BlockTestResult> {
        self.test_blocks_where(|_| true).await
    }

    /// Runs the tests of the blocks whose key `keep` accepts, ordered by
    /// block and test; the others do not run.
    pub async fn test_blocks_where(&self, keep: impl Fn(&str) -> bool) -> Vec<BlockTestResult> {
        let mut keys: Vec<&String> = self.blocks.keys().filter(|k| keep(k)).collect();
        keys.sort();
        let mut results = Vec::new();
        for key in keys {
            results.extend(block_run::run_tests(&self.blocks[key], &self.scripts).await);
        }
        results
    }
}

/// Every pipeline of the bundle; step pipelines are checked against the
/// block contracts first. Problems go to `problems` (and, with code and
/// position, to `diagnostics`).
fn compile_pipelines(
    cx: &plan::Cx,
    problems: &mut Vec<String>,
    diagnostics: &mut Vec<decyra_model::Diagnostic>,
) -> HashMap<String, Arc<Plan>> {
    let mut pipelines = HashMap::new();
    for (name, pipeline) in &cx.bundle.pipelines {
        let (spec, layout) = match steps::prepare(pipeline, cx) {
            Ok(prepared) => prepared,
            Err(found) => {
                problems.extend(found.iter().map(|d| format!("pipeline '{name}': {d}")));
                diagnostics.extend(found);
                continue;
            }
        };
        match plan::compile(name, &spec, cx) {
            Ok(mut plan) => {
                plan.layout = layout;
                pipelines.insert(name.clone(), Arc::new(plan));
            }
            Err(errors) => {
                problems.extend(
                    errors
                        .into_iter()
                        .map(|e| format!("pipeline '{name}': {e}")),
                );
            }
        }
    }
    pipelines
}

/// The script engine of a revision: module packages plus the bundle's
/// scripts as importable libraries.
/// What each block of the bundle that tells reads and gives
/// (`NodeType::ports`: the model blocks), by name, for an analysis of the
/// bundle (`decyra check`); a block that does not tell or does not compile
/// is left out.
pub fn block_ports(
    bundle: &Bundle,
    registry: &Registry,
) -> std::collections::BTreeMap<String, decyra_sdk::Ports> {
    let Ok(registry) = registry.for_bundle(bundle) else {
        return std::collections::BTreeMap::new();
    };
    let scripts = Arc::new(scripts(bundle, &registry));
    let (connections, blocks) = (Connections::default(), block::Blocks::default());
    let cx = plan::Cx {
        bundle,
        blocks: &blocks,
        scripts: &scripts,
        connections: &connections,
        registry: &registry,
        observer: None,
    };
    let names = bundle.scripts.values().flat_map(|r| r.spec.blocks.keys());
    names
        .filter_map(|name| Some((name.clone(), script_blocks::ports(&cx, name).ok()??)))
        .collect()
}

fn scripts(bundle: &Bundle, registry: &Registry) -> Scripts {
    let mut scripts = Scripts::with_packages(registry.script_packages());
    let depth = bundle
        .scripts
        .values()
        .filter_map(|s| s.spec.max_expr_depth)
        .max();
    scripts.raise_expr_depth(depth.unwrap_or_default());
    scripts.set_libraries(
        bundle
            .scripts
            .keys()
            .filter_map(|name| Some((name.clone(), bundle.script_source(name)?.to_owned())))
            .collect(),
    );
    scripts
}
