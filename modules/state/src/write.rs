//! `write`, `update` and `modify`.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Path, StateStore, Step, Template, WriteOutcome,
    async_trait, parse_config,
};
use rhai::AST;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::{ConditionConfig, ConditionTemplate, require, store};

pub struct WriteType;
pub struct UpdateType;
pub struct ModifyType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WriteConfig {
    /// The store written to.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// The value written (a template).
    value: Value,
    /// Writes only when: `exists`, `notExists`, or `{versionIs: …}` (the stored version).
    condition: Option<ConditionConfig>,
    /// The value counts as missing this many seconds after the write (the
    /// store removes it later, e.g. MongoDB by its TTL index).
    ttl_seconds: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct UpdateConfig {
    /// The store written to.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// The changes, in one atomic step: `{set: {path, value}}`, `{increment: {path, by, start}}`,
    /// `{remove: {path}}`.
    ops: Vec<StepConfig>,
    /// Applies only when: `exists`, `notExists`, or `{versionIs: …}` (the stored version).
    condition: Option<ConditionConfig>,
    /// Also put out the value after the write (same atomic step), e.g. the
    /// number a counter gave: `{applied, value}`.
    #[serde(default)]
    return_value: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
enum StepConfig {
    Set {
        path: String,
        value: Value,
    },
    /// A missing value starts at `start` (default 0).
    Increment {
        path: String,
        by: Value,
        start: Option<Value>,
    },
    Remove {
        path: String,
    },
}

/// Read-modify-write: the script receives `old` and returns the new value.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ModifyConfig {
    /// The store written to (it needs a version field).
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// The script that gets the stored value as `old` (null when there is none) and gives the new
    /// value; written conditional on the version, retried on a conflict.
    script_ref: String,
}

struct Write {
    store: Arc<dyn StateStore>,
    key: Template,
    value: Template,
    condition: Option<ConditionTemplate>,
    ttl_seconds: Option<u32>,
}

struct Update {
    store: Arc<dyn StateStore>,
    key: Template,
    steps: Vec<(StepKind, Path, Option<Template>)>,
    condition: Option<ConditionTemplate>,
    return_value: bool,
}

#[derive(Clone)]
enum StepKind {
    Set,
    Increment(Option<Value>),
    Remove,
}

struct Modify {
    store: Arc<dyn StateStore>,
    key: Template,
    script: AST,
}

impl NodeType for WriteType {
    fn kind(&self) -> &'static str {
        "write"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<WriteConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: WriteConfig = parse_config(config)?;
        let store = store(cx, &config.datasource_ref)?;
        let condition = ConditionTemplate::compile(config.condition.as_ref(), store.as_ref(), cx)?;
        if config.ttl_seconds.is_some() {
            require(store.as_ref(), |c| c.expiring, "ttlSeconds (no expiry)")?;
        }
        let (key, value) = (cx.template(&config.key)?, cx.template(&config.value)?);
        Ok(Box::new(Write {
            store,
            key,
            value,
            condition,
            ttl_seconds: config.ttl_seconds,
        }))
    }
}

impl NodeType for UpdateType {
    fn kind(&self) -> &'static str {
        "update"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<UpdateConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: UpdateConfig = parse_config(config)?;
        let store = store(cx, &config.datasource_ref)?;
        require(
            store.as_ref(),
            |c| c.partial_update,
            "update (no partial updates)",
        )?;
        let condition = ConditionTemplate::compile(config.condition.as_ref(), store.as_ref(), cx)?;
        let steps = config
            .ops
            .iter()
            .map(|step| compile_step(step, cx))
            .collect::<Result<_, _>>()?;
        Ok(Box::new(Update {
            store,
            key: cx.template(&config.key)?,
            steps,
            condition,
            return_value: config.return_value,
        }))
    }
}

fn compile_step(
    step: &StepConfig,
    cx: &mut CompileCx,
) -> Result<(StepKind, Path, Option<Template>), String> {
    Ok(match step {
        StepConfig::Set { path, value } => {
            (StepKind::Set, Path::parse(path)?, Some(cx.template(value)?))
        }
        StepConfig::Increment { path, by, start } => {
            if start.as_ref().is_some_and(|s| !s.is_number()) {
                return Err(format!("increment '{path}': start must be a number"));
            }
            let kind = StepKind::Increment(start.clone());
            (kind, Path::parse(path)?, Some(cx.template(by)?))
        }
        StepConfig::Remove { path } => (StepKind::Remove, Path::parse(path)?, None),
    })
}

impl NodeType for ModifyType {
    fn kind(&self) -> &'static str {
        "modify"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<ModifyConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ModifyConfig = parse_config(config)?;
        let store = store(cx, &config.datasource_ref)?;
        require(store.as_ref(), |c| c.versioned, "modify (no version field)")?;
        let script = cx.script(&config.script_ref)?;
        Ok(Box::new(Modify {
            store,
            key: cx.template(&config.key)?,
            script,
        }))
    }
}

#[async_trait]
impl Node for Write {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let condition = ConditionTemplate::resolve(self.condition.as_ref(), ev)?;
        let (key, value) = (ev.template(&self.key)?, ev.template(&self.value)?);
        let stamp = decyra_sdk::Stamp {
            updated_at: None,
            expires_at: self.ttl_seconds.map(|ttl| now() + i64::from(ttl)),
        };
        let outcome = (self.store)
            .put(&key, &value, condition, stamp, ev.deadline)
            .await;
        Ok(applied(outcome.map_err(|e| e.to_string())?))
    }
}

#[async_trait]
impl Node for Update {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let condition = ConditionTemplate::resolve(self.condition.as_ref(), ev)?;
        let mut steps = Vec::with_capacity(self.steps.len());
        for (kind, path, template) in &self.steps {
            let value = template.as_ref().map(|t| ev.template(t)).transpose()?;
            steps.push(match (kind, value) {
                (StepKind::Set, Some(value)) => Step::Set(path.clone(), value),
                (StepKind::Increment(None), Some(by)) => Step::Increment(path.clone(), by),
                (StepKind::Increment(Some(start)), Some(by)) => {
                    Step::IncrementFrom(path.clone(), by, start.clone())
                }
                _ => Step::Remove(path.clone()),
            });
        }
        let key = ev.template(&self.key)?;
        let store = &self.store;
        if self.return_value {
            let value = store
                .update_returning(&key, &steps, condition, ev.deadline)
                .await;
            let value = value.map_err(|e| e.to_string())?;
            return Ok(json!({"applied": value.is_some(), "value": value}));
        }
        let outcome = store.update(&key, &steps, condition, ev.deadline).await;
        Ok(applied(outcome.map_err(|e| e.to_string())?))
    }
}

/// Runs the script with `old` (null when absent) and stores its result,
/// retrying on concurrent changes until the deadline.
#[async_trait]
impl Node for Modify {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let (key, deadline) = (ev.template(&self.key)?, ev.deadline);
        let merge =
            |old: Option<&Value>| ev.script_with(&self.script, "old", old.unwrap_or(&Value::Null));
        decyra_sdk::modify(
            self.store.as_ref(),
            &key,
            decyra_sdk::Stamp::default(),
            deadline,
            merge,
        )
        .await
        .map_err(|e| e.to_string())
    }
}

fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn applied(outcome: WriteOutcome) -> Value {
    json!({ "applied": outcome == WriteOutcome::Applied })
}
