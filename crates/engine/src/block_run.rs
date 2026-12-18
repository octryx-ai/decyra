//! Built-in node `block`: uses a building block behind its contract. The
//! node's inputs and settings are checked when the bundle loads (names,
//! fixed values, types) and again with the values of each execution; the
//! block sees only them, and what comes out must match its outputs.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_model::block::{Field, TenantProperty};
use decyra_sdk::{CompileCx, Eval, Scripts, Table, Template, parse_config};
use futures_util::future::BoxFuture;
use futures_util::{StreamExt, TryStreamExt};
use rhai::Scope;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::block::{Body, CompiledBlock, merged};
use crate::plan::Cx;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct BlockConfig {
    /// `name@version`, e.g. `risk-zone@1.2.0`.
    block: String,
    /// The block's inputs (templates).
    #[serde(default)]
    input: Map<String, Value>,
    /// The block's settings; a template only where it allows a tenant property.
    #[serde(default)]
    settings: Map<String, Value>,
    /// Run the block once per element of this list (a template); `input`
    /// then sees `item` and `index`. The output is the list of the block's
    /// outputs, in order.
    each: Option<Value>,
    /// With `each`: at most this many runs at once (default 4).
    parallel: Option<usize>,
    /// Declared gauge families the node replaces when it succeeds: they
    /// keep exactly the series written inside it (e.g. by its `each` loop).
    #[serde(default, rename = "replaceGauges")]
    replace_gauges: Vec<String>,
}

pub(crate) struct BlockUse {
    pub block: Arc<CompiledBlock>,
    input: Template,
    settings: Template,
    /// Settings from a tenant property with its state.
    from_tenant: Vec<crate::tenant_setting::FromTenant>,
    each: Option<(Template, usize)>,
    replace: Vec<String>,
}

pub(crate) fn compile_use(
    config: &decyra_sdk::Config,
    module_cx: &mut CompileCx,
    cx: &Cx,
) -> Result<BlockUse, String> {
    let config: BlockConfig = parse_config(config)?;
    let block = cx.blocks.get(&config.block, cx)?;
    if let Some(unknown) = config.input.keys().find(|k| !block.inputs.contains_key(*k)) {
        return Err(format!("{} has no input '{unknown}'", block.key));
    }
    let missing = block
        .inputs
        .iter()
        .find(|(k, f)| !f.optional && !config.input.contains_key(*k));
    if let Some((name, _)) = missing {
        return Err(format!("{} needs input '{name}'", block.key));
    }
    let mut settings = config.settings;
    let from_tenant = crate::tenant_setting::split(&block, &mut settings, module_cx)?;
    let tenant_given: Vec<&str> = from_tenant
        .iter()
        .map(crate::tenant_setting::FromTenant::setting)
        .collect();
    check_settings(&block, &settings, &tenant_given)?;
    crate::metric::check_replace(&config.replace_gauges, cx.bundle)?;
    let each = match (&config.each, config.parallel) {
        (Some(list), parallel) => Some((module_cx.template(list)?, parallel.unwrap_or(4).max(1))),
        (None, Some(_)) => return Err("parallel needs each".into()),
        (None, None) => None,
    };
    Ok(BlockUse {
        each,
        replace: config.replace_gauges,
        input: module_cx.template(&Value::Object(config.input))?,
        settings: module_cx.template(&Value::Object(settings))?,
        from_tenant,
        block,
    })
}

/// Settings the node gives: declared, a template only where a tenant
/// property is allowed, literals of the declared type; none left unset.
fn check_settings(
    block: &CompiledBlock,
    given: &Map<String, Value>,
    from_tenant: &[&str],
) -> Result<(), String> {
    for (name, value) in given {
        let setting = block
            .settings
            .get(name)
            .ok_or_else(|| format!("{} has no setting '{name}' to set", block.key))?;
        let mut sources = Vec::new();
        Template::sources(value, &mut sources);
        if !sources.is_empty() && setting.tenant_property != TenantProperty::Allowed {
            return Err(format!(
                "{}: setting '{name}' takes a fixed value",
                block.key
            ));
        }
        if sources.is_empty() && !setting.kind.accepts(value) {
            return Err(format!(
                "{}: setting '{name}' has the wrong type",
                block.key
            ));
        }
    }
    let unset = (block.settings.keys()).find(|k| {
        !block.defaults.contains_key(*k)
            && !given.contains_key(*k)
            && !from_tenant.contains(&k.as_str())
    });
    match unset {
        Some(name) => Err(format!("{} needs setting '{name}'", block.key)),
        None => Ok(()),
    }
}

/// Runs the block for one node of an execution (with `each`, once per
/// element of the list); with `replaceGauges` as a replace scope.
pub(crate) async fn run_use(
    used: &BlockUse,
    plan: &crate::Plan,
    ev: &mut Eval<'_>,
) -> Result<Value, String> {
    if used.replace.is_empty() {
        return run_items(used, &plan.scripts, ev).await;
    }
    let written = crate::replace::Written::open(&used.replace);
    let output = written.within(run_items(used, &plan.scripts, ev)).await?;
    written.commit(plan.observer.as_ref());
    Ok(output)
}

async fn run_items(used: &BlockUse, scripts: &Scripts, ev: &mut Eval<'_>) -> Result<Value, String> {
    let mut settings = ev.template(&used.settings)?;
    crate::tenant_setting::apply(&used.from_tenant, &used.block, ev, &mut settings)?;
    let Some((list, parallel)) = &used.each else {
        let input = ev.template(&used.input)?;
        return run(&used.block, scripts, input, settings, ev.deadline).await;
    };
    let Value::Array(items) = ev.template(list)? else {
        return Err(format!("{}: each must be a list", used.block.key));
    };
    let mut inputs = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let extra = [("item", item), ("index", &json!(index))];
        inputs.push(ev.template_with(&used.input, &extra)?);
    }
    let deadline = ev.deadline;
    let runs = inputs.into_iter().enumerate().map(|(index, input)| {
        let run = run(&used.block, scripts, input, settings.clone(), deadline);
        async move { run.await.map_err(|e| format!("item {index}: {e}")) }
    });
    let outputs: Vec<Value> = futures_util::stream::iter(runs)
        .buffered(*parallel)
        .try_collect()
        .await?;
    Ok(Value::Array(outputs))
}

/// Checks the inputs, runs the body with only `input` and `settings`, and
/// checks what comes out against the declared outputs.
pub(crate) fn run<'a>(
    block: &'a CompiledBlock,
    scripts: &'a Scripts,
    input: Value,
    settings: Value,
    deadline: Instant,
) -> BoxFuture<'a, Result<Value, String>> {
    Box::pin(async move {
        let key = &block.key;
        check(&block.inputs, &input, "input").map_err(|e| format!("{key}: {e}"))?;
        let settings = merged(block, settings);
        let output = match &block.body {
            Body::Rhai(ast) => {
                let mut scope = Scope::new();
                scope.push_constant_dynamic("input", Table::of(&input));
                scope.push_constant_dynamic("settings", Table::of(&settings));
                Eval::new(scripts, scope, deadline).script(ast)?
            }
            Body::External(body) => body.run(input.clone(), settings, deadline).await?,
            Body::Flow(plan) => {
                let payload = json!({"input": input, "settings": settings});
                let event = decyra_sdk::Event {
                    payload,
                    meta: Map::new(),
                };
                let run = crate::trace::run_all(plan.clone(), event).await;
                run.map_err(|e| e.to_string())?
                    .response
                    .map_or(Value::Null, |r| r.body)
            }
        };
        check(&block.outputs, &output, "output").map_err(|e| format!("{key}: {e}"))?;
        if let Some(extra) = output
            .as_object()
            .and_then(|o| o.keys().find(|k| !block.outputs.contains_key(*k)))
        {
            return Err(format!("{key}: undeclared output '{extra}'"));
        }
        Ok(output)
    })
}

/// Every declared field: present (unless optional) and of its type.
fn check(fields: &BTreeMap<String, Field>, values: &Value, what: &str) -> Result<(), String> {
    let values = values
        .as_object()
        .ok_or_else(|| format!("{what} must be a map"))?;
    for (name, field) in fields {
        match values.get(name).filter(|v| !v.is_null()) {
            None if field.optional => {}
            None => return Err(format!("{what} '{name}' is missing")),
            Some(value) if !field.kind.accepts(value) => {
                return Err(format!("{what} '{name}' must be {:?}", field.kind).to_lowercase());
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The outcome of one test of a block.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockTestResult {
    pub block: String,
    pub test: String,
    /// `None` when it passed, otherwise what went wrong.
    pub failure: Option<String>,
    /// How long the test ran, in milliseconds.
    pub duration_ms: f64,
}

/// Runs every test of `block`: each expected output must come out.
pub(crate) async fn run_tests(block: &CompiledBlock, scripts: &Scripts) -> Vec<BlockTestResult> {
    let mut results = Vec::new();
    for test in &block.tests {
        let started = Instant::now();
        let deadline = started + block.timeout.unwrap_or(Duration::from_secs(5));
        let input = Value::Object(test.input.clone());
        let settings = Value::Object(test.settings.clone());
        let failure = match run(block, scripts, input, settings, deadline).await {
            Err(error) => Some(error),
            Ok(output) => test
                .expect
                .iter()
                .find(|(name, value)| output.get(*name) != Some(*value))
                .map(|(name, value)| {
                    let got = output.get(name).cloned().unwrap_or_default();
                    format!("output '{name}': expected {value}, got {got}")
                }),
        };
        results.push(BlockTestResult {
            block: block.key.clone(),
            test: test.name.clone(),
            failure,
            duration_ms: started.elapsed().as_secs_f64() * 1000.0,
        });
    }
    results
}
