//! `redis_get`: plain string keys, e.g. records another system writes as
//! JSON text; all keys in one round trip (`MGET`), `null` for a missing one.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use super::{decode, server, within};
use crate::store::RedisStore;

pub struct GetType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GetConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// One key; the output is its value.
    key: Option<Value>,
    /// Instead: a list of keys (or a template that yields one); the output
    /// is a list in the same order.
    keys: Option<Value>,
    /// Parse each value as JSON (text that is not JSON stays text);
    /// default false: the stored text.
    #[serde(default)]
    json: bool,
}

struct Get {
    server: Arc<RedisStore>,
    keys: Template,
    one: bool,
    json: bool,
}

impl NodeType for GetType {
    fn kind(&self) -> &'static str {
        "redis_get"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<GetConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        match parse_config::<GetConfig>(config) {
            Ok(GetConfig { keys: Some(_), .. }) => vec![Variable::new("", "list")],
            _ => Vec::new(),
        }
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: GetConfig = parse_config(config)?;
        let (keys, one) = match (&config.key, &config.keys) {
            (Some(key), None) => (key, true),
            (None, Some(keys)) => (keys, false),
            _ => return Err("give either key or keys".into()),
        };
        Ok(Box::new(Get {
            server: server(cx, &config.datasource_ref)?,
            keys: cx.template(keys)?,
            one,
            json: config.json,
        }))
    }
}

#[async_trait]
impl Node for Get {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let keys = match ev.template(&self.keys)? {
            Value::Array(keys) if !self.one => keys,
            Value::Array(_) => return Err("key must be one key, not a list".into()),
            one if self.one => vec![one],
            other => return Err(format!("keys must be a list, got {other}")),
        };
        let keys = (keys.iter())
            .map(|key| self.server.key(key).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut values = self.mget(&keys, ev.deadline).await?;
        if self.one {
            return Ok(values.pop().unwrap_or(Value::Null));
        }
        Ok(Value::Array(values))
    }
}

impl Get {
    /// `MGET`; nothing to ask for no keys.
    async fn mget(
        &self,
        keys: &[String],
        deadline: std::time::Instant,
    ) -> Result<Vec<Value>, String> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mget = redis::cmd("MGET").arg(keys).clone();
        let mut connection = self.server.connection.clone();
        let texts: Vec<Option<String>> =
            within(deadline, mget.query_async(&mut connection)).await?;
        Ok(texts
            .into_iter()
            .map(|text| match text {
                None => Value::Null,
                Some(text) if self.json => decode(text),
                Some(text) => Value::String(text),
            })
            .collect())
    }
}
