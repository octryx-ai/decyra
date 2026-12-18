//! `redis_hash`: fields with JSON values under one key, e.g. changes
//! buffered until a later event; `take` reads and deletes them at once.

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Instant;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{decode, key, needs, only_for, server, within};
use crate::store::RedisStore;

pub struct HashType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Op {
    /// All fields; `{}` when the key does not exist.
    Get,
    /// Writes `fields`; puts out `{set: <number of fields>}`.
    Set,
    /// All fields, deleting the key in the same transaction.
    Take,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HashConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// The key of the hash (a template).
    key: Value,
    /// `get` (all fields; `{}` without the key), `set` (writes `fields`; gives `{set: n}`) or
    /// `take` (all fields, deleting the key in the same transaction).
    op: Op,
    /// `set`: field → value, or a template that yields such a map.
    fields: Option<Value>,
    /// `set`: expiry of the key, renewed by every set.
    ttl_seconds: Option<NonZeroU64>,
}

struct Hash {
    server: Arc<RedisStore>,
    key: Template,
    action: Action,
    ttl: Option<NonZeroU64>,
}

enum Action {
    Get,
    Set(Template),
    Take,
}

impl NodeType for HashType {
    fn kind(&self) -> &'static str {
        "redis_hash"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<HashConfig>()
    }

    /// The fields of `get` and `take` are not known before the run.
    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        match parse_config::<HashConfig>(config).map(|c| c.op) {
            Ok(Op::Set) => vec![Variable::new("set", "integer")],
            _ => Vec::new(),
        }
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: HashConfig = parse_config(config)?;
        if !matches!(config.op, Op::Set) {
            only_for("set", "fields", config.fields.is_some())?;
            only_for("set", "ttlSeconds", config.ttl_seconds.is_some())?;
        }
        let action = match config.op {
            Op::Get => Action::Get,
            Op::Set => Action::Set(cx.template(needs("set", "fields", config.fields.as_ref())?)?),
            Op::Take => Action::Take,
        };
        Ok(Box::new(Hash {
            server: server(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            action,
            ttl: config.ttl_seconds,
        }))
    }
}

#[async_trait]
impl Node for Hash {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = key(&self.server, ev, &self.key)?;
        match &self.action {
            Action::Get => self.get(&key, ev.deadline).await,
            Action::Set(fields) => {
                let Value::Object(fields) = ev.template(fields)? else {
                    return Err("fields must evaluate to a map".into());
                };
                self.set(&key, &fields, ev.deadline).await
            }
            Action::Take => self.take(&key, ev.deadline).await,
        }
    }
}

impl Hash {
    async fn get(&self, key: &str, deadline: Instant) -> Result<Value, String> {
        let mut connection = self.server.connection.clone();
        let all = redis::cmd("HGETALL").arg(key).clone();
        Ok(fields(
            within(deadline, all.query_async(&mut connection)).await?,
        ))
    }

    async fn take(&self, key: &str, deadline: Instant) -> Result<Value, String> {
        let mut pipe = redis::pipe();
        pipe.atomic().cmd("HGETALL").arg(key);
        pipe.cmd("DEL").arg(key).ignore();
        let mut connection = self.server.connection.clone();
        let (all,) = within(deadline, pipe.query_async(&mut connection)).await?;
        Ok(fields(all))
    }

    /// `HSET` and, with a TTL, `EXPIRE` in one transaction.
    async fn set(
        &self,
        key: &str,
        fields: &Map<String, Value>,
        deadline: Instant,
    ) -> Result<Value, String> {
        if fields.is_empty() {
            return Ok(json!({"set": 0}));
        }
        let mut hset = redis::cmd("HSET");
        hset.arg(key);
        for (name, value) in fields {
            hset.arg(name).arg(value.to_string());
        }
        let mut pipe = redis::pipe();
        pipe.atomic().add_command(hset).ignore();
        if let Some(ttl) = self.ttl {
            pipe.cmd("EXPIRE").arg(key).arg(ttl.get()).ignore();
        }
        let mut connection = self.server.connection.clone();
        within::<()>(deadline, pipe.query_async(&mut connection)).await?;
        Ok(json!({"set": fields.len()}))
    }
}

fn fields(all: HashMap<String, String>) -> Value {
    Value::Object(
        all.into_iter()
            .map(|(name, text)| (name, decode(text)))
            .collect(),
    )
}
