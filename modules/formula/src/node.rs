//! Node `formula`: one formula, or a formula set, translated once at load
//! into a Rhai script with the bundle's library functions.

use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Table, async_trait};
use rhai::{AST, Dynamic};
use serde_json::Value;

use crate::config::{self, FormulaConfig};
use crate::library;
use crate::program::program;
use crate::typed::{self, Types};

pub(crate) struct FormulaType;

struct FormulaNode {
    ast: AST,
    /// The declared types of a set, given to each run.
    types: Option<Types>,
}

impl NodeType for FormulaType {
    fn kind(&self) -> &'static str {
        "formula"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FormulaConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        #[cfg(feature = "native-units")]
        if let Some(unit) = config.get("unit").and_then(Value::as_str)
            && crate::native::selected(unit)
        {
            return crate::native::compile(config, cx);
        }
        let config: FormulaConfig = decyra_sdk::parse_config(config)?;
        let paths = cx.file_paths();
        let texts = (paths.iter().filter(|p| library::is_library(p)))
            .map(|p| cx.file(p).map(|text| (*p, text)))
            .collect::<Result<Vec<_>, _>>()?;
        let library = library::load(texts)?;
        let files = |path: &str| cx.file(path).map(str::to_owned);
        let depth = config.max_expr_depth.unwrap_or(0).max(cx.expr_depth());
        let blocks = |name: &str| cx.block_ports(name);
        let blocks = config::Blocks::Known(&blocks);
        let (source, types, needs) = program(&config, &library, (&files, blocks), depth)?;
        // The engine checks that every `nodes.<id>` in it is a dependency;
        // the library bodies the step defines may nest as deep as they need.
        let ast = cx.code_with_depth(&source, depth.max(needs))?;
        Ok(Box::new(FormulaNode {
            ast,
            types: (!types.is_empty()).then_some(types),
        }))
    }
}

#[async_trait]
impl Node for FormulaNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        match &self.types {
            Some(types) => {
                ev.script_with_dynamic(&self.ast, typed::VAR, Dynamic::from(types.clone()))
            }
            None => ev.script(&self.ast),
        }
    }

    /// The step's value for later steps: the table its JSON form gives,
    /// built without JSON (a set's record has hundreds of fields).
    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        let vars = (self.types.iter())
            .map(|types| (typed::VAR, Dynamic::from(types.clone())))
            .collect();
        Some(
            ev.script_dynamic_with(&self.ast, vars)
                .and_then(|v| Table::settle(&v)),
        )
    }

    /// Called from a script (`run_block`, `BLOCK`): the same program, with
    /// the block's `input` as the only node (`input.x`, `nodes.input.x`),
    /// its result kept as a Rhai value.
    fn run_in_script(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        let input = ev.var("input").unwrap_or(Dynamic::UNIT);
        let nodes = rhai::Map::from_iter([("input".into(), input)]);
        let mut vars = vec![("nodes", Dynamic::from_map(nodes))];
        if let Some(types) = &self.types {
            vars.push((typed::VAR, Dynamic::from(types.clone())));
        }
        Some(ev.script_dynamic_with(&self.ast, vars))
    }
}
