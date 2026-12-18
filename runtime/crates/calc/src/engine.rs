//! The engine formulas run on without the processor: the value helpers of
//! `decyra-values` (also the profile rows) and the functions of the formula language
//! (`runtime::register`), with the processor's engine settings (no
//! optimizer, no string interner) and expression depth.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use decyra_values::ports::Callable;
use rhai::{Dynamic, Engine, EvalAltResult, ImmutableString};

/// The blocks formulas call by name, without the processor.
pub type Blocks = BTreeMap<String, Arc<dyn Callable>>;

/// A script engine for compiled formulas and formula sets.
pub struct Calc {
    engine: Engine,
    blocks: Option<Arc<Blocks>>,
}

impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

impl Calc {
    pub fn new() -> Self {
        let mut engine = Engine::new();
        engine.set_optimization_level(rhai::OptimizationLevel::None);
        engine.set_max_strings_interned(0);
        decyra_values::ieee::register(&mut engine);
        decyra_values::table::register(&mut engine);
        decyra_values::defaults::register(&mut engine);
        decyra_values::loose::register(&mut engine);
        decyra_values::matrix::register(&mut engine);
        decyra_values::rows::register(&mut engine);
        crate::runtime::register(&mut engine);
        engine.set_max_expr_depths(crate::depth::ENGINE, crate::depth::ENGINE / 2);
        Self {
            engine,
            blocks: None,
        }
    }

    /// The blocks `BLOCK(…)` and a set's `block` entries call by name (e.g.
    /// `decyra_models::block::Block`): a set binds their results by name
    /// as in the processor.
    #[must_use]
    pub fn with_blocks(mut self, blocks: Blocks) -> Self {
        let blocks = Arc::new(blocks);
        let calls = Arc::clone(&blocks);
        let run =
            move |name: ImmutableString, input: Dynamic| -> Result<Dynamic, Box<EvalAltResult>> {
                let block = (calls.get(name.as_str()))
                    .ok_or_else(|| format!("BLOCK: there is no block '{name}'"))?;
                block
                    .call(input)
                    .map_err(|e| format!("block '{name}': {e}").into())
            };
        self.engine.register_fn("run_block", run);
        self.blocks = Some(blocks);
        self
    }

    /// What block `name` reads and gives, for the expansion of a set.
    pub(crate) fn block_ports(
        &self,
        name: &str,
    ) -> Result<Option<decyra_values::ports::Ports>, String> {
        let blocks = self
            .blocks
            .as_ref()
            .ok_or("no blocks are given here (`Calc::with_blocks`)")?;
        let block = blocks
            .get(name)
            .ok_or_else(|| format!("block '{name}': there is no such block"))?;
        Ok(block.ports())
    }

    pub(crate) fn has_blocks(&self) -> bool {
        self.blocks.is_some()
    }

    /// The Rhai modules a library's function bodies import, by name.
    #[must_use]
    pub fn with_libraries(mut self, sources: HashMap<String, String>) -> Self {
        self.engine
            .set_module_resolver(decyra_values::libraries::Libraries::new(sources));
        self
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub(crate) fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }
}
