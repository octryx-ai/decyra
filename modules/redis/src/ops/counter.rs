//! `redis_counter`: adds to a counter and puts out the new value.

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

pub struct CounterType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CounterConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// Added per run, may be negative; default 1.
    #[serde(default = "one")]
    by: Value,
    /// Set by the run that creates the counter and kept by later ones (a
    /// fixed window); without it the counter does not expire.
    ttl_seconds: Option<NonZeroU64>,
}

fn one() -> Value {
    json!(1)
}

struct Counter {
    server: Arc<RedisStore>,
    key: Template,
    by: Template,
    ttl: Option<NonZeroU64>,
}

impl NodeType for CounterType {
    fn kind(&self) -> &'static str {
        "redis_counter"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<CounterConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("", "integer")]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: CounterConfig = parse_config(config)?;
        Ok(Box::new(Counter {
            server: server(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            by: cx.template(&config.by)?,
            ttl: config.ttl_seconds,
        }))
    }
}

/// `SET key 0 EX ttl NX` and `INCRBY` in one transaction: only the run
/// that creates the counter sets its expiry.
#[async_trait]
impl Node for Counter {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = key(&self.server, ev, &self.key)?;
        let by = ev.template(&self.by)?;
        let by = by
            .as_i64()
            .ok_or_else(|| format!("by must be an integer, got {by}"))?;
        let mut pipe = redis::pipe();
        pipe.atomic();
        if let Some(ttl) = self.ttl {
            pipe.cmd("SET").arg(&key).arg(0).arg("EX").arg(ttl.get());
            pipe.arg("NX").ignore();
        }
        pipe.cmd("INCRBY").arg(&key).arg(by);
        let mut connection = self.server.connection.clone();
        let (value,): (i64,) = within(ev.deadline, pipe.query_async(&mut connection)).await?;
        Ok(json!(value))
    }
}
