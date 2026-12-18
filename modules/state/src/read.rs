//! `lookup` and `batch_lookup`.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, KeyResult, Node, NodeType, StateStore, Template, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use crate::store::store;

pub struct LookupType;
pub struct BatchLookupType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct LookupConfig {
    /// The store read from.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// Read the newest write for sure (`DynamoDB`: `ConsistentRead`; never
    /// from a cache), e.g. before handing out a number.
    #[serde(default)]
    consistent: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BatchLookupConfig {
    /// The store read from.
    datasource_ref: String,
    /// The keys (a template giving a list), read in one batch.
    keys: Value,
}

struct Lookup {
    store: Arc<dyn StateStore>,
    key: Template,
    consistent: bool,
}

struct BatchLookup {
    store: Arc<dyn StateStore>,
    keys: Template,
}

impl NodeType for LookupType {
    fn kind(&self) -> &'static str {
        "lookup"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<LookupConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: LookupConfig = parse_config(config)?;
        Ok(Box::new(Lookup {
            store: store(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            consistent: config.consistent,
        }))
    }
}

impl NodeType for BatchLookupType {
    fn kind(&self) -> &'static str {
        "batch_lookup"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<BatchLookupConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: BatchLookupConfig = parse_config(config)?;
        Ok(Box::new(BatchLookup {
            store: store(cx, &config.datasource_ref)?,
            keys: cx.template(&config.keys)?,
        }))
    }
}

/// The value, or `null` when the key does not exist.
#[async_trait]
impl Node for Lookup {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = ev.template(&self.key)?;
        let record = if self.consistent {
            self.store.get_consistent(&key, ev.deadline).await
        } else {
            self.store.get(&key, ev.deadline).await
        };
        Ok(record
            .map_err(|e| e.to_string())?
            .map_or(Value::Null, |r| r.value))
    }
}

/// Values in key order, `null` for missing keys. An unresolved key fails
/// the node: treating it as missing would silently change decisions.
#[async_trait]
impl Node for BatchLookup {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let Value::Array(keys) = ev.template(&self.keys)? else {
            return Err("keys must evaluate to an array".into());
        };
        let results = self
            .store
            .batch_get(&keys, ev.deadline)
            .await
            .map_err(|e| e.to_string())?;
        results
            .into_iter()
            .enumerate()
            .map(|(i, result)| match result {
                KeyResult::Found(record) => Ok(record.value),
                KeyResult::Missing => Ok(Value::Null),
                KeyResult::Unresolved(reason) => Err(format!("key {i} unresolved: {reason}")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array)
    }
}
