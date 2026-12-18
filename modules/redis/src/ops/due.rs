//! `redis_due`: items due at a time, in a sorted set scored by epoch
//! seconds; `take` removes due items in one script, so concurrent sweeps
//! (also on other pods) never get the same item.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use redis::Script;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{decode, key, needs, number, only_for, server, within};
use crate::store::RedisStore;

/// Flagged (`#!lua`, Redis/Valkey 7+) like every script here; `allow-oom`
/// because it only removes, so a full server can still be drained.
const TAKE: &str = r"#!lua flags=allow-oom
local due = redis.call('ZRANGE', KEYS[1], '-inf', ARGV[1], 'BYSCORE', 'LIMIT', 0, ARGV[2])
for _, member in ipairs(due) do redis.call('ZREM', KEYS[1], member) end
return due
";

const DEFAULT_LIMIT: NonZeroU32 = NonZeroU32::new(100).unwrap();

pub struct DueType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Op {
    /// Schedules `member` at `at`; puts out `{added: 0|1}` (0: rescheduled).
    Add,
    /// Removes and puts out the due members, earliest first.
    Take,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DueConfig {
    /// The store of type `redis`.
    datasource_ref: String,
    /// The key of the schedule (a template).
    key: Value,
    /// `add` (schedules `member` at `at`; gives `{added: 0|1}`) or `take` (removes and gives the
    /// due members, earliest first).
    op: Op,
    /// `add`: the item, any JSON value.
    member: Option<Value>,
    /// `add`: when it is due, epoch seconds.
    at: Option<Value>,
    /// `take`: items with a time up to this one are due, epoch seconds;
    /// default now.
    now: Option<Value>,
    /// `take`: at most this many items; default 100.
    limit: Option<NonZeroU32>,
}

struct Due {
    server: Arc<RedisStore>,
    key: Template,
    action: Action,
}

enum Action {
    Add {
        member: Template,
        at: Template,
    },
    Take {
        now: Option<Template>,
        limit: NonZeroU32,
        script: Script,
    },
}

impl NodeType for DueType {
    fn kind(&self) -> &'static str {
        "redis_due"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<DueConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        match parse_config::<DueConfig>(config).map(|c| c.op) {
            Ok(Op::Add) => vec![Variable::new("added", "integer")],
            Ok(Op::Take) => vec![Variable::new("", "list")],
            Err(_) => Vec::new(),
        }
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: DueConfig = parse_config(config)?;
        Ok(Box::new(Due {
            server: server(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            action: action(&config, cx)?,
        }))
    }
}

fn action(config: &DueConfig, cx: &mut CompileCx<'_>) -> Result<Action, String> {
    Ok(match config.op {
        Op::Add => {
            only_for("take", "now", config.now.is_some())?;
            only_for("take", "limit", config.limit.is_some())?;
            Action::Add {
                member: cx.template(needs("add", "member", config.member.as_ref())?)?,
                at: cx.template(needs("add", "at", config.at.as_ref())?)?,
            }
        }
        Op::Take => {
            only_for("add", "member", config.member.is_some())?;
            only_for("add", "at", config.at.is_some())?;
            Action::Take {
                now: config
                    .now
                    .as_ref()
                    .map(|now| cx.template(now))
                    .transpose()?,
                limit: config.limit.unwrap_or(DEFAULT_LIMIT),
                script: Script::new(TAKE),
            }
        }
    })
}

#[async_trait]
impl Node for Due {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = key(&self.server, ev, &self.key)?;
        match &self.action {
            Action::Add { member, at } => {
                let at = number(&ev.template(at)?, "at")?;
                let member = ev.template(member)?.to_string();
                self.add(&key, &member, at, ev.deadline).await
            }
            Action::Take { now, limit, script } => {
                let now = match now {
                    Some(now) => number(&ev.template(now)?, "now")?,
                    None => epoch_seconds(),
                };
                self.take(script, &key, now, limit.get(), ev.deadline).await
            }
        }
    }
}

impl Due {
    /// `ZADD`: a member scheduled again keeps only its new time.
    async fn add(
        &self,
        key: &str,
        member: &str,
        at: f64,
        deadline: Instant,
    ) -> Result<Value, String> {
        let mut connection = self.server.connection.clone();
        let add = redis::cmd("ZADD").arg(key).arg(at).arg(member).clone();
        let added: i64 = within(deadline, add.query_async(&mut connection)).await?;
        Ok(json!({"added": added}))
    }

    /// Due members, earliest first, removed by the script.
    async fn take(
        &self,
        script: &Script,
        key: &str,
        now: f64,
        limit: u32,
        deadline: Instant,
    ) -> Result<Value, String> {
        let mut invocation = script.key(key);
        invocation.arg(now).arg(limit);
        let mut connection = self.server.connection.clone();
        let due: Vec<String> = within(deadline, invocation.invoke_async(&mut connection)).await?;
        Ok(Value::Array(due.into_iter().map(decode).collect()))
    }
}

fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}
