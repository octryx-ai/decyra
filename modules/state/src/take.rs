//! `take`: reads a value and deletes it in one atomic step, e.g. the
//! context a request left (`write` with `ttlSeconds`) that the later advice
//! of the same transaction reads once.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, StateStore, Template, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use crate::store::store;

pub struct TakeType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TakeConfig {
    /// The store read from.
    datasource_ref: String,
    /// The key (a template); the value is removed as it is read.
    key: Value,
}

struct Take {
    store: Arc<dyn StateStore>,
    key: Template,
}

impl NodeType for TakeType {
    fn kind(&self) -> &'static str {
        "take"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<TakeConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: TakeConfig = parse_config(config)?;
        let store = store(cx, &config.datasource_ref)?;
        if !store.takes() {
            return Err("the datasource does not support take (read and delete)".into());
        }
        Ok(Box::new(Take {
            store,
            key: cx.template(&config.key)?,
        }))
    }
}

/// The value, or `null` when there is none (never written, expired, or
/// already taken).
#[async_trait]
impl Node for Take {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = ev.template(&self.key)?;
        let record = self.store.take(&key, ev.deadline).await;
        Ok(record
            .map_err(|e| e.to_string())?
            .map_or(Value::Null, |r| r.value))
    }
}
