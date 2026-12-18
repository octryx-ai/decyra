//! Module `cron`: entrypoints on a schedule (UTC, optional seconds field).
//! With `lockRef`, every firing runs on at most one pod: each pod tries to
//! take the lease `<lockKey>#<fire time>` with its own owner token; only
//! one gets it. The lease stays as the firing's marker until it expires;
//! it is released (by its owner only) when the run did not start (`Busy`),
//! so a pod that comes later can still run the firing.
//! With `tenants`, each firing runs once per tenant, one after the other,
//! with `meta.tenant` set (marker `<lockKey>#<tenant>#<fire time>`): a fixed
//! list, or `{from: <datasource>}` for every tenant its tenant source knows
//! at that firing (optionally only those with property `has`, or with value
//! `equals`), so tenants added later are picked up.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use croner::Cron;
use croner::parser::CronParser;
use decyra_module_tenants::{Selection, TenantSource};
use decyra_sdk::{
    Config, Event, Mode, Registry, RunResult, Runner, StateStore, Trigger, TriggerCx, TriggerType,
    parse_config,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::warn;

decyra_sdk::register!("cron", register);

fn register(registry: &mut Registry) {
    registry.trigger(CronType);
}

/// How long a firing lease is kept; long enough for every pod to see it.
const MARKER_SECONDS: i64 = 86_400;

struct CronType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CronConfig {
    schedule: String,
    /// State datasource for the firing leases; without it every pod runs.
    lock_ref: Option<String>,
    /// Lease prefix, unique per schedule; required with `lockRef`.
    lock_key: Option<String>,
    /// Run each firing once per tenant (sets `meta.tenant`).
    #[serde(default)]
    tenants: TenantsConfig,
    /// Fixed fields of every payload, besides `fireTime` and `scheduledAt`.
    #[serde(default)]
    payload: Map<String, Value>,
}

/// The tenants of a firing.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum TenantsConfig {
    /// Fixed tenant keys; none: one firing without a tenant.
    List(Vec<String>),
    /// Every tenant of a tenant source at the firing.
    Source(SourceConfig),
}

impl Default for TenantsConfig {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct SourceConfig {
    /// Datasource that delivers tenants.
    from: String,
    /// Only tenants whose own (or inherited) value of this property is set.
    has: Option<String>,
    /// With `has`: only this value, or lists containing it.
    equals: Option<Value>,
}

#[derive(Clone)]
enum Tenants {
    Fixed(Arc<[String]>),
    Source(Arc<Selection>, Option<Value>),
}

impl Tenants {
    fn prepare(config: TenantsConfig, cx: &TriggerCx<'_>) -> Result<Self, String> {
        let config = match config {
            TenantsConfig::List(list) => return Ok(Self::Fixed(list.into())),
            TenantsConfig::Source(config) => config,
        };
        if config.equals.is_some() && config.has.is_none() {
            return Err("tenants: equals needs has".into());
        }
        let source = (cx.connections.get(&config.from))
            .and_then(decyra_sdk::Connection::native::<Arc<dyn TenantSource>>)
            .ok_or_else(|| format!("tenants: datasource '{}' delivers no tenants", config.from))?;
        let selection = Selection::new(Arc::clone(&source), config.has);
        Ok(Self::Source(Arc::new(selection), config.equals))
    }

    /// The tenant keys of a firing now; `None`: one firing without a tenant.
    fn current(&self) -> Result<Option<Vec<String>>, String> {
        match self {
            Self::Fixed(list) if list.is_empty() => Ok(None),
            Self::Fixed(list) => Ok(Some(list.to_vec())),
            Self::Source(selection, equals) => {
                let tenants = selection.tenants(equals.as_ref())?;
                let key = |t: &Value| t["tenant"].as_str().map(str::to_owned);
                Ok(Some(tenants.iter().filter_map(key).collect()))
            }
        }
    }
}

#[derive(Clone)]
struct Lock {
    store: Arc<dyn StateStore>,
    key: String,
    /// This trigger's owner token: unique per process and trigger.
    owner: Arc<str>,
}

fn owner() -> Arc<str> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos:x}-{n}", std::process::id()).into()
}

#[derive(Clone)]
struct CronTrigger {
    cron: Arc<Cron>,
    lock: Option<Lock>,
    tenants: Tenants,
    payload: Arc<Map<String, Value>>,
}

impl TriggerType for CronType {
    fn kind(&self) -> &'static str {
        "cron"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<CronConfig>()
    }

    fn prepare(&self, config: &Config, cx: &TriggerCx<'_>) -> Result<Box<dyn Trigger>, String> {
        let config: CronConfig = parse_config(config)?;
        let cron = CronParser::new()
            .parse(&config.schedule)
            .map_err(|e| format!("schedule: {e}"))?;
        let lock = match (config.lock_ref, config.lock_key) {
            (Some(name), Some(key)) => {
                let connection = cx
                    .connections
                    .get(&name)
                    .ok_or_else(|| format!("Datasource '{name}' does not exist"))?;
                let store = connection
                    .state
                    .clone()
                    .ok_or_else(|| format!("Datasource '{name}' offers no state"))?;
                // Each firing leaves a lease; without versions and expiry no
                // lease is taken and no firing would ever run.
                if !store.leases() {
                    return Err(format!(
                        "Datasource '{name}' cannot hold leases (DynamoDB needs versionField and expiryField)"
                    ));
                }
                Some(Lock {
                    store,
                    key,
                    owner: owner(),
                })
            }
            (None, None) => None,
            _ => return Err("lockRef and lockKey go together".into()),
        };
        if let Some(reserved) = ["fireTime", "scheduledAt"]
            .iter()
            .find(|k| config.payload.contains_key(**k))
        {
            return Err(format!("payload: '{reserved}' is set by the schedule"));
        }
        Ok(Box::new(CronTrigger {
            cron: Arc::new(cron),
            lock,
            tenants: Tenants::prepare(config.tenants, cx)?,
            payload: Arc::new(config.payload),
        }))
    }
}

impl Trigger for CronTrigger {
    fn start(&self, runner: Arc<dyn Runner>, tasks: &TaskTracker, token: CancellationToken) {
        tasks.spawn(self.clone().run(runner, token));
    }
}

impl CronTrigger {
    async fn run(self, runner: Arc<dyn Runner>, token: CancellationToken) {
        loop {
            let now = Timestamp::now().to_zoned(TimeZone::UTC);
            let next = match self.cron.find_next_occurrence(&now, false) {
                Ok(next) => next,
                Err(error) => return warn!(%error, "schedule has no next firing"),
            };
            let wait = next
                .timestamp()
                .duration_since(now.timestamp())
                .unsigned_abs();
            tokio::select! {
                () = token.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            let fire = next.timestamp().as_second();
            let scheduled = next.timestamp().to_string();
            match self.tenants.current() {
                Ok(None) => self.fire(&runner, fire, &scheduled, None).await,
                Ok(Some(tenants)) => {
                    for tenant in &tenants {
                        self.fire(&runner, fire, &scheduled, Some(tenant)).await;
                    }
                }
                Err(error) => warn!(fire, %error, "tenants unknown; firing skipped"),
            }
        }
    }

    /// Runs one firing (for one tenant) if this pod claims it.
    async fn fire(
        &self,
        runner: &Arc<dyn Runner>,
        fire: i64,
        scheduled: &str,
        tenant: Option<&str>,
    ) {
        let Some(claimed) = self.claim(fire, tenant).await else {
            return;
        };
        let mut payload = (*self.payload).clone();
        payload.insert("fireTime".into(), json!(fire));
        payload.insert("scheduledAt".into(), json!(scheduled));
        let mut meta = Map::new();
        if let Some(tenant) = tenant {
            meta.insert("tenant".into(), json!(tenant));
        }
        let event = Event {
            payload: Value::Object(payload),
            meta,
        };
        let result = runner.run(event, Mode::Await).await;
        if !matches!(result, RunResult::Completed(_)) {
            warn!(fire, tenant, ?result, "scheduled run did not complete");
        }
        if let (RunResult::Busy, Some((lock, marker))) = (result, claimed) {
            let deadline = Instant::now() + Duration::from_secs(5);
            let released = lock.store.release(&marker, &lock.owner, deadline).await;
            if let Err(error) = released {
                warn!(fire, %error, "firing lease not released; it expires");
            }
        }
    }

    /// `Some` when this pod runs the firing (for `tenant`), with the lease
    /// it took (none without a lock).
    async fn claim(&self, fire: i64, tenant: Option<&str>) -> Option<Option<(&Lock, Value)>> {
        let Some(lock) = &self.lock else {
            return Some(None);
        };
        let marker = match tenant {
            Some(tenant) => json!(format!("{}#{tenant}#{fire}", lock.key)),
            None => json!(format!("{}#{fire}", lock.key)),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let lease = lock
            .store
            .lease(&marker, &lock.owner, fire + MARKER_SECONDS, deadline);
        match lease.await {
            Ok(true) => Some(Some((lock, marker))),
            Ok(false) => None,
            Err(error) => {
                warn!(fire, %error, "firing lease not taken; skipped");
                None
            }
        }
    }
}
