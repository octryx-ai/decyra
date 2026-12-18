//! `redis_seen` and `redis_mark`: deduplication in two steps. A run checks
//! early whether a key was marked (no write) and marks it only after its
//! writes succeeded, so a run that fails in between leaves the event
//! unmarked and its redelivery is processed. Same keys as `redis_claim`.

use std::num::NonZeroU64;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{key, server, within};
use crate::store::RedisStore;

pub struct SeenType;

pub struct MarkType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SeenConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MarkConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// How long the mark holds; renewed by every mark.
    ttl_seconds: NonZeroU64,
}

struct Seen {
    server: Arc<RedisStore>,
    key: Template,
}

struct Mark {
    server: Arc<RedisStore>,
    key: Template,
    ttl: NonZeroU64,
}

impl NodeType for SeenType {
    fn kind(&self) -> &'static str {
        "redis_seen"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<SeenConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("seen", "boolean")]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: SeenConfig = parse_config(config)?;
        Ok(Box::new(Seen {
            server: server(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
        }))
    }
}

impl NodeType for MarkType {
    fn kind(&self) -> &'static str {
        "redis_mark"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<MarkConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("marked", "boolean")]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: MarkConfig = parse_config(config)?;
        Ok(Box::new(Mark {
            server: server(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            ttl: config.ttl_seconds,
        }))
    }
}

/// `EXISTS key`.
#[async_trait]
impl Node for Seen {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = key(&self.server, ev, &self.key)?;
        let exists = redis::cmd("EXISTS").arg(&key).clone();
        let mut connection = self.server.connection.clone();
        let seen: bool = within(ev.deadline, exists.query_async(&mut connection)).await?;
        Ok(json!({"seen": seen}))
    }
}

/// `SET key 1 EX ttl`.
#[async_trait]
impl Node for Mark {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = key(&self.server, ev, &self.key)?;
        let set = redis::cmd("SET")
            .arg(&key)
            .arg(1)
            .arg("EX")
            .arg(self.ttl.get())
            .clone();
        let mut connection = self.server.connection.clone();
        within::<()>(ev.deadline, set.query_async(&mut connection)).await?;
        Ok(json!({"marked": true}))
    }
}
