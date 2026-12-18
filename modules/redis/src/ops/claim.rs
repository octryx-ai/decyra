//! `redis_claim`: the first run for a key claims it until the TTL ends,
//! e.g. to process a redelivered event only once.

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

pub struct ClaimType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClaimConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// The key (a template).
    key: Value,
    /// How long the claim holds; later runs for the key get `false` until then.
    ttl_seconds: NonZeroU64,
}

struct Claim {
    server: Arc<RedisStore>,
    key: Template,
    ttl: NonZeroU64,
}

impl NodeType for ClaimType {
    fn kind(&self) -> &'static str {
        "redis_claim"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ClaimConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("claimed", "boolean")]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ClaimConfig = parse_config(config)?;
        Ok(Box::new(Claim {
            server: server(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            ttl: config.ttl_seconds,
        }))
    }
}

/// `SET key 1 NX EX ttl`.
#[async_trait]
impl Node for Claim {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = key(&self.server, ev, &self.key)?;
        let set = redis::cmd("SET")
            .arg(&key)
            .arg(1)
            .arg("NX")
            .arg("EX")
            .arg(self.ttl.get())
            .clone();
        let mut connection = self.server.connection.clone();
        let claimed: bool = within(ev.deadline, set.query_async(&mut connection)).await?;
        Ok(json!({"claimed": claimed}))
    }
}
