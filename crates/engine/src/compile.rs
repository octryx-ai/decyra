//! Compiles single nodes. `rhai`, `respond` and `data` are built in because
//! the engine owns the language, the response boundary and the values scripts
//! see; every other type comes from a registered module.

use decyra_model::pipeline::{Node, OnError};
use decyra_sdk::{CompileCx, parse_config};
use serde::Deserialize;
use serde_json::Value;

use crate::node::{Action, CompiledNode, Recovery};
use crate::plan::Cx;

pub(crate) const RESPOND: &str = "respond";
const RHAI: &str = "rhai";
const DATA: &str = "data";
const BLOCK: &str = "block";
const METRIC: &str = "metric";

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RhaiConfig {
    script_ref: String,
}

/// A JSON or YAML file of the bundle, read once per revision and shared by
/// every execution (e.g. large parameter tables).
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DataConfig {
    pub(crate) file: String,
    /// Only these fields of the file's object (the rest is not kept), e.g.
    /// the small settings of a file whose large tables a block reads.
    #[serde(default)]
    pub(crate) fields: Vec<String>,
    /// The file is a field table (`{"fields": [{name, type, default}]}`):
    /// the value is a schema for `state(…)` in scripts, built once.
    #[serde(default)]
    pub(crate) schema: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RespondConfig {
    #[serde(default = "ok")]
    status: u16,
    body: Value,
}

fn ok() -> u16 {
    200
}

/// A node's condition, compiled.
fn condition(cx: &Cx, when: &str) -> Result<rhai::AST, String> {
    (cx.scripts.compile_expression(when)).map_err(|e| format!("condition '{when}': {e}"))
}

/// The compiled node and the expression sources it uses.
pub(crate) fn compile_node(
    node: &Node,
    deps: Vec<usize>,
    cx: &Cx,
) -> Result<(CompiledNode, Vec<String>), String> {
    let source = |name: &str| cx.bundle.script_source(name);
    let files = |path: &str| cx.bundle.bytes(path);
    let paths = || {
        let (texts, binaries) = (cx.bundle.files.keys(), cx.bundle.binaries.keys());
        texts.chain(binaries).map(String::as_str).collect()
    };
    let blocks = |name: &str| crate::script_blocks::ports(cx, name);
    let module_cx = CompileCx::new(cx.scripts, cx.connections, &source, &files);
    let list = || crate::script_blocks::definitions(cx);
    let mut module_cx = module_cx
        .with_definitions(&list)
        .with_paths(&paths)
        .with_blocks(&blocks);
    let action = action(node, &mut module_cx, cx)?;
    let when = node.when.as_deref().map(|when| condition(cx, when));
    let when = when.transpose()?;
    let recovery = match &node.on_error {
        OnError::Fail => Recovery::Fail,
        OnError::Fallback(value) => Recovery::Fallback(module_cx.template(value)?),
        OnError::Skip => Recovery::Skip,
    };
    let own = node.timeout_ms.map(std::time::Duration::from_millis);
    // A block's deadline applies; the node may only shorten it.
    let timeout = match &action {
        Action::Block(used) => own.into_iter().chain(used.block.timeout).min(),
        _ => own,
    };
    let compiled = CompiledNode {
        id: node.id.clone(),
        part: node.part.clone(),
        authored_at: node.authored_at.clone(),
        deps,
        dependents: Vec::new(),
        when,
        timeout,
        recovery,
        action,
    };
    Ok((compiled, module_cx.take_sources()))
}

/// Config schemas of the built-in node types.
pub fn builtin_schemas() -> serde_json::Map<String, Value> {
    let mut schemas = serde_json::Map::new();
    schemas.insert(RHAI.into(), decyra_sdk::schema_of::<RhaiConfig>());
    schemas.insert(RESPOND.into(), decyra_sdk::schema_of::<RespondConfig>());
    schemas.insert(DATA.into(), decyra_sdk::schema_of::<DataConfig>());
    schemas.insert(
        METRIC.into(),
        decyra_sdk::schema_of::<crate::metric::MetricConfig>(),
    );
    schemas.insert(
        BLOCK.into(),
        decyra_sdk::schema_of::<crate::block_run::BlockConfig>(),
    );
    schemas
}

fn action(node: &Node, module_cx: &mut CompileCx, cx: &Cx) -> Result<Action, String> {
    match node.kind.as_str() {
        RHAI => {
            let config: RhaiConfig = parse_config(&node.config)?;
            Ok(Action::Rhai(module_cx.script(&config.script_ref)?))
        }
        DATA => Ok(Action::Data(data(&parse_config(&node.config)?, module_cx)?)),
        METRIC => Ok(Action::Metric(Box::new(crate::metric::compile(
            &node.config,
            module_cx,
            cx.bundle,
        )?))),
        BLOCK => Ok(Action::Block(Box::new(crate::block_run::compile_use(
            &node.config,
            module_cx,
            cx,
        )?))),
        RESPOND => {
            let config: RespondConfig = parse_config(&node.config)?;
            Ok(Action::Respond {
                status: config.status,
                body: module_cx.template(&config.body)?,
            })
        }
        kind => {
            let node_type = cx
                .registry
                .node_type(kind)
                .ok_or_else(|| format!("no module provides node type '{kind}'"))?;
            Ok(Action::Module(node_type.compile(&node.config, module_cx)?))
        }
    }
}

/// The value of a `data` step (also the data of a script block): the file
/// as a table, or with `schema: true` as the schema of `state(…)`.
pub(crate) fn data(config: &DataConfig, module_cx: &CompileCx) -> Result<rhai::Dynamic, String> {
    let at = |e: String| format!("data file '{}': {e}", config.file);
    let text = module_cx.file(&config.file)?;
    let value = decyra_model::data_file::parse(&config.file, text).map_err(at)?;
    if config.schema {
        if !config.fields.is_empty() {
            return Err(at("`fields` does not apply to a schema".into()));
        }
        let schema = decyra_sdk::defaults::Schema::parse(&value).map_err(at)?;
        return Ok(rhai::Dynamic::from(schema));
    }
    let value = picked(value, &config.fields).map_err(at)?;
    Ok(decyra_sdk::Table::of(&value))
}

/// The named fields of an object (all of it when none are named).
fn picked(value: Value, fields: &[String]) -> Result<Value, String> {
    if fields.is_empty() {
        return Ok(value);
    }
    let Value::Object(mut map) = value else {
        return Err("`fields` needs an object".into());
    };
    (fields.iter())
        .map(|f| {
            Ok((
                f.clone(),
                map.remove(f).ok_or_else(|| format!("no field '{f}'"))?,
            ))
        })
        .collect::<Result<serde_json::Map<_, _>, String>>()
        .map(Value::Object)
}
