//! Building blocks of a bundle, compiled once per revision: a Rhai script,
//! a preset (another block with settings fixed) or a small flow of its own.
//! Each block is compiled at most once, however many nodes use it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use decyra_model::block::{BlockSpec, BlockTest, Field, Implementation, Setting};
use decyra_model::pipeline::{Node, OnError, PipelineSpec};
use rhai::AST;
use serde_json::{Map, Value, json};

use crate::plan::{self, Cx, Plan};

#[derive(Clone)]
pub(crate) enum Body {
    Rhai(AST),
    Flow(Arc<Plan>),
    /// Code run by a block runtime of a module, e.g. `WebAssembly`.
    External(Arc<dyn decyra_sdk::BlockBody>),
}

pub(crate) struct CompiledBlock {
    pub key: String,
    pub inputs: BTreeMap<String, Field>,
    pub outputs: BTreeMap<String, Field>,
    /// Settings a node may set.
    pub settings: BTreeMap<String, Setting>,
    /// Values used when a node does not set them: defaults, preset values.
    pub defaults: Map<String, Value>,
    pub timeout: Option<Duration>,
    pub body: Body,
    pub tests: Vec<BlockTest>,
}

/// Compiled blocks by `name@version`; a block that uses itself is refused.
#[derive(Default)]
pub(crate) struct Blocks {
    done: RefCell<HashMap<String, Result<Arc<CompiledBlock>, String>>>,
    busy: RefCell<BTreeSet<String>>,
}

impl Blocks {
    pub fn get(&self, key: &str, cx: &Cx) -> Result<Arc<CompiledBlock>, String> {
        if let Some(done) = self.done.borrow().get(key) {
            return done.clone();
        }
        if !self.busy.borrow_mut().insert(key.to_owned()) {
            return Err(format!("block '{key}' uses itself"));
        }
        let result = compile(key, cx);
        self.busy.borrow_mut().remove(key);
        self.done
            .borrow_mut()
            .insert(key.to_owned(), result.clone());
        result
    }

    /// Every block that compiled.
    pub fn compiled(&self) -> HashMap<String, Arc<CompiledBlock>> {
        self.done
            .borrow()
            .iter()
            .filter_map(|(key, block)| Some((key.clone(), block.clone().ok()?)))
            .collect()
    }
}

/// The spec of `key`, whose datasources must exist.
fn spec_of<'a>(key: &str, cx: &Cx<'a>) -> Result<&'a BlockSpec, String> {
    let resource = cx
        .bundle
        .blocks
        .get(key)
        .ok_or_else(|| format!("block '{key}' does not exist"))?;
    let spec = &resource.spec;
    let mut needs = spec.needs.iter();
    if let Some(missing) = needs.find(|n| !cx.bundle.datasources.contains_key(*n)) {
        return Err(format!("block '{key}' needs datasource '{missing}'"));
    }
    Ok(spec)
}

fn compile(key: &str, cx: &Cx) -> Result<Arc<CompiledBlock>, String> {
    let spec = spec_of(key, cx)?;
    let body = match &spec.implementation {
        Implementation::Rhai { script_ref } => script(key, script_ref, cx)?,
        Implementation::Composite { nodes, output } => {
            Body::Flow(Arc::new(flow(key, nodes, output, spec.timeout_ms, cx)?))
        }
        Implementation::Preset { block: base, .. } => cx.blocks.get(base, cx)?.body.clone(),
        Implementation::Wasm {
            file,
            sha256,
            limits,
        } => wasm(key, file, sha256, limits, cx)?,
    };
    let defaults = spec.settings.iter();
    let mut block = CompiledBlock {
        key: key.to_owned(),
        inputs: spec.inputs.clone(),
        outputs: spec.outputs.clone(),
        settings: spec.settings.clone(),
        defaults: defaults
            .filter_map(|(name, s)| Some((name.clone(), s.default.clone()?)))
            .collect(),
        timeout: spec.timeout_ms.map(Duration::from_millis),
        body,
        tests: spec.tests.clone(),
    };
    if let Implementation::Preset {
        block: base,
        settings,
    } = &spec.implementation
    {
        let base = cx.blocks.get(base, cx)?;
        preset(&mut block, &base, settings)?;
    }
    Ok(Arc::new(block))
}

/// The component file, checked against its pin, prepared by the `wasm` runtime.
fn wasm(
    key: &str,
    file: &str,
    sha256: &str,
    limits: &Map<String, Value>,
    cx: &Cx,
) -> Result<Body, String> {
    let runtime = cx
        .registry
        .block_runtime_of("wasm")
        .ok_or_else(|| format!("block '{key}': no module runs wasm blocks"))?;
    let code = cx
        .bundle
        .bytes(file)
        .ok_or_else(|| format!("block '{key}': file '{file}' not found"))?;
    let actual = decyra_sdk::sha256_hex(code);
    if !actual.eq_ignore_ascii_case(sha256) {
        return Err(format!(
            "block '{key}': '{file}' has sha256 {actual}, not the pinned one"
        ));
    }
    let body = runtime
        .prepare(code, limits)
        .map_err(|e| format!("block '{key}': {e}"))?;
    Ok(Body::External(body))
}

fn script(key: &str, script_ref: &str, cx: &Cx) -> Result<Body, String> {
    let source = cx
        .bundle
        .script_source(script_ref)
        .ok_or_else(|| format!("block '{key}': script '{script_ref}' does not exist"))?;
    let ast = cx
        .scripts
        .compile(source)
        .map_err(|e| format!("block '{key}': {e}"))?;
    Ok(Body::Rhai(ast))
}

/// Takes the contract of `base`; the fixed settings are no longer settable
/// by a node.
fn preset(
    block: &mut CompiledBlock,
    base: &CompiledBlock,
    fixed: &Map<String, Value>,
) -> Result<(), String> {
    let key = &block.key;
    if !block.inputs.is_empty() || !block.outputs.is_empty() || !block.settings.is_empty() {
        return Err(format!(
            "preset '{key}' takes inputs, outputs and settings from '{}'",
            base.key
        ));
    }
    for (name, value) in fixed {
        let setting = base
            .settings
            .get(name)
            .ok_or_else(|| format!("preset '{key}': '{}' has no setting '{name}'", base.key))?;
        if !setting.kind.accepts(value) {
            return Err(format!(
                "preset '{key}': setting '{name}' has the wrong type"
            ));
        }
    }
    block.inputs.clone_from(&base.inputs);
    block.outputs.clone_from(&base.outputs);
    block.settings = base.settings.clone();
    block.settings.retain(|name, _| !fixed.contains_key(name));
    block.defaults.clone_from(&base.defaults);
    block.defaults.extend(fixed.clone());
    block.timeout = block.timeout.or(base.timeout);
    Ok(())
}

/// The nodes of a composite block plus a `respond` with its `output`.
fn flow(
    key: &str,
    nodes: &[Node],
    output: &Value,
    timeout_ms: Option<u64>,
    cx: &Cx,
) -> Result<Plan, String> {
    let mut nodes = nodes.to_vec();
    let respond = Node {
        id: "output".into(),
        kind: crate::compile::RESPOND.into(),
        depends_on: nodes.iter().map(|n| n.id.clone()).collect(),
        when: None,
        timeout_ms: None,
        part: None,
        on_error: OnError::Fail,
        authored_at: None,
        config: Map::from_iter([("body".to_owned(), output.clone())]),
    };
    nodes.push(respond);
    // The node that uses the block bounds the time; this only caps it.
    let budget = timeout_ms.unwrap_or(60_000);
    let spec = PipelineSpec {
        timeout_ms: budget,
        background_timeout_ms: budget,
        parts: Vec::new(),
        nodes,
        steps: Vec::new(),
        defaults: decyra_model::steps::StepDefaults::default(),
        replace_gauges: Vec::new(),
    };
    plan::compile(&format!("block {key}"), &spec, cx).map_err(|errors| errors.join("; "))
}

/// Settings as the block sees them: defaults overridden by the node's.
pub(crate) fn merged(block: &CompiledBlock, given: Value) -> Value {
    let mut settings = block.defaults.clone();
    if let Value::Object(given) = given {
        settings.extend(given);
    }
    json!(settings)
}
