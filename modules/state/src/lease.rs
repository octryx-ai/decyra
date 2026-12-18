//! `lease` and `release`: a section of a flow that runs for one key at a
//! time across all processors (e.g. the updates of one card). `lease` takes
//! the store's lease on the key for a new owner of this run, waiting up to
//! `waitMillis` while another owner holds it; its value is `{owner}`, which
//! `release` names to end the lease. A run that fails before `release`
//! leaves the lease until `ttlSeconds` pass, unless the lease says
//! `releaseAtEnd` (what a `lock:` block writes): then the run also releases
//! it when it ends, failed or not.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, StateStore, Template, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::store;

pub struct LeaseType;
pub struct ReleaseType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct LeaseConfig {
    /// The store that holds the leases.
    datasource_ref: String,
    /// What is locked (a template), e.g. `card:${stream.card}`.
    key: Value,
    /// How long the lease lasts unless released.
    ttl_seconds: u64,
    /// How long to wait while another owner holds it (0: one attempt).
    #[serde(default)]
    wait_millis: u64,
    /// The pause between attempts.
    #[serde(default = "default_retry")]
    retry_millis: u64,
    /// Also release when the run ends, failed or not.
    #[serde(default)]
    release_at_end: bool,
}

fn default_retry() -> u64 {
    50
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReleaseConfig {
    /// The store that holds the leases.
    datasource_ref: String,
    /// What was locked (a template), as the lease named it.
    key: Value,
    /// The owner the `lease` step gave (`${lock.owner}`).
    owner: Value,
}

fn leasing(cx: &mut CompileCx<'_>, name: &str) -> Result<Arc<dyn StateStore>, String> {
    let store = store(cx, name)?;
    if !store.leases() {
        return Err("the datasource does not support leases".into());
    }
    Ok(store)
}

impl NodeType for LeaseType {
    fn kind(&self) -> &'static str {
        "lease"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<LeaseConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: LeaseConfig = parse_config(config)?;
        Ok(Box::new(Lease {
            store: leasing(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            ttl: i64::try_from(config.ttl_seconds).map_err(|_| "ttlSeconds: too large")?,
            wait: Duration::from_millis(config.wait_millis),
            retry: Duration::from_millis(config.retry_millis.max(1)),
            at_end: config.release_at_end,
        }))
    }
}

impl NodeType for ReleaseType {
    fn kind(&self) -> &'static str {
        "release"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ReleaseConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ReleaseConfig = parse_config(config)?;
        Ok(Box::new(Release {
            store: leasing(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            owner: cx.template(&config.owner)?,
        }))
    }
}

struct Lease {
    store: Arc<dyn StateStore>,
    key: Template,
    ttl: i64,
    wait: Duration,
    retry: Duration,
    at_end: bool,
}

struct Release {
    store: Arc<dyn StateStore>,
    key: Template,
    owner: Template,
}

fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[async_trait]
impl Node for Lease {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = ev.template(&self.key)?;
        let owner = uuid::Uuid::new_v4().to_string();
        let until = Instant::now() + self.wait;
        loop {
            let taken = (self.store)
                .lease(&key, &owner, now() + self.ttl, ev.deadline)
                .await
                .map_err(|e| e.to_string())?;
            if taken {
                if self.at_end {
                    let (store, key, held) = (Arc::clone(&self.store), key.clone(), owner.clone());
                    // Released again after a `release` step: that is a no-op.
                    ev.at_end(async move {
                        let deadline = Instant::now() + Duration::from_secs(5);
                        let _ = store.release(&key, &held, deadline).await;
                    });
                }
                return Ok(json!({"owner": owner}));
            }
            let next = Instant::now() + self.retry;
            if next > until || next > ev.deadline {
                return Err(format!("lease {key}: held by another owner"));
            }
            tokio::time::sleep(self.retry).await;
        }
    }
}

#[async_trait]
impl Node for Release {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let key = ev.template(&self.key)?;
        let owner = ev.template(&self.owner)?;
        let owner = owner
            .as_str()
            .ok_or("owner: the text the lease step gave")?;
        let released = (self.store)
            .release(&key, owner, ev.deadline)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"released": released}))
    }
}
