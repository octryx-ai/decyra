//! Process settings from the environment. Everything behavioural lives in
//! the bundle; these only describe where and how the process runs.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result};

mod ports;
mod release;

use release::{plugin_sync, pull};

#[derive(Clone)]
pub struct Settings {
    /// Standalone: the bundle directory, e.g. a mounted `ConfigMap`.
    /// Pull: the cache directory holding pulled releases.
    pub bundle: PathBuf,
    pub listen: SocketAddr,
    /// `DECYRA_ADMIN_LISTEN`: a port of its own for metrics, catalog, `OpenAPI`,
    /// schemas and the run endpoints; the request port then keeps only
    /// `/_decyra/health` and `/_decyra/ready`.
    pub admin_listen: Option<SocketAddr>,
    /// `DECYRA_ADMIN_TOKEN`: the bearer token those endpoints require.
    pub admin_token: Option<String>,
    /// `DECYRA_NODE_HISTOGRAM`, checked at start (`node_buckets`).
    pub node_histogram: crate::node_buckets::Resolution,
    /// `DECYRA_NODE_CPU`: CPU time per node (`node_cpu`), off by default.
    pub node_cpu: bool,
    /// Standalone: how often the bundle digest is checked for changes.
    pub reload_every: Duration,
    /// How often the request port's TLS material is read again
    /// (`DECYRA_TLS_RELOAD_SECONDS`, `0` = never).
    pub tls_reload_every: Option<Duration>,
    /// Concurrent background continuations; beyond this, requests are rejected.
    pub background_limit: usize,
    /// Time given to in-flight work on shutdown.
    pub shutdown_grace: Duration,
    /// After the stop signal: not ready, but still serving this long, so
    /// load balancers stop sending first (`DECYRA_SHUTDOWN_READY_DELAY_MS`).
    pub shutdown_ready_delay: Duration,
    /// Enables `POST /_decyra/run/{pipeline}` for manual executions.
    pub enable_run: bool,
    /// Largest accepted request body.
    pub max_body_bytes: usize,
    /// Directory of named secrets (`${secret:name}`), e.g. a mounted Kubernetes secret.
    pub secrets_dir: Option<PathBuf>,
    /// Directory of named settings (`${setting:name}`), e.g. a mounted config map.
    pub settings_dir: Option<PathBuf>,
    /// Limits of the script engines (`DECYRA_SCRIPT_MAX_*`).
    pub script_limits: decyra_sdk::ScriptLimits,
    /// Node statistics into `ClickHouse` (`DECYRA_STATS_URL`), besides Prometheus.
    pub stats: Option<crate::stats::StatsSettings>,
    /// The workbench for the studio (`DECYRA_WORKBENCH_LISTEN`, `…_TOKEN`,
    /// `…_MAX_BODY_BYTES`).
    pub workbench: Option<crate::workbench::WorkbenchSettings>,
    /// Releases pulled from the authoring system (`DECYRA_PULL_URL`).
    pub pull: Option<crate::pull::PullSettings>,
    /// The plugin folder (`DECYRA_PLUGIN_DIR`).
    pub plugin_dir: Option<PathBuf>,
    /// Approved plugins pulled into the plugin folder (`DECYRA_PLUGIN_SYNC`).
    pub plugin_sync: Option<crate::plugin_sync::PluginSyncSettings>,
    /// Large files behind pointers: store (`DECYRA_ARTIFACTS…`) and cache.
    pub artifacts: decyra_artifacts::Settings,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").finish_non_exhaustive()
    }
}

/// `DECYRA_NODE_HISTOGRAM`, with `DECYRA_SLOW_MS` checked on the way (`slow`).
fn observability() -> Result<crate::node_buckets::Resolution> {
    crate::slow::from_env().map_err(anyhow::Error::msg)?;
    crate::node_buckets::from_env().map_err(anyhow::Error::msg)
}

impl Settings {
    pub fn from_env() -> Result<Self> {
        let pull = pull()?;
        let cache: PathBuf = optional("DECYRA_CACHE_DIR", "/tmp/decyra-cache")?;
        let bundle = match &pull {
            None => required("DECYRA_BUNDLE")?.into(),
            Some(_) => cache.clone(),
        };
        Self {
            bundle,
            listen: optional("DECYRA_LISTEN", "0.0.0.0:8080")?,
            admin_listen: std::env::var("DECYRA_ADMIN_LISTEN")
                .ok()
                .map(|v| v.parse().context("DECYRA_ADMIN_LISTEN"))
                .transpose()?,
            admin_token: std::env::var("DECYRA_ADMIN_TOKEN")
                .ok()
                .filter(|t| !t.is_empty()),
            node_histogram: observability()?,
            node_cpu: optional("DECYRA_NODE_CPU", "false")?,
            reload_every: Duration::from_millis(optional("DECYRA_RELOAD_MS", "2000")?),
            tls_reload_every: tls_reload_every()?,
            background_limit: optional("DECYRA_BACKGROUND_LIMIT", "256")?,
            shutdown_grace: Duration::from_millis(optional("DECYRA_SHUTDOWN_GRACE_MS", "30000")?),
            shutdown_ready_delay: Duration::from_millis(optional(
                "DECYRA_SHUTDOWN_READY_DELAY_MS",
                "5000",
            )?),
            enable_run: optional("DECYRA_ENABLE_RUN", "false")?,
            max_body_bytes: optional("DECYRA_MAX_BODY_BYTES", "1048576")?,
            secrets_dir: std::env::var_os("DECYRA_SECRETS_DIR").map(PathBuf::from),
            settings_dir: std::env::var_os("DECYRA_SETTINGS_DIR").map(PathBuf::from),
            script_limits: script_limits()?,
            stats: stats()?,
            workbench: workbench()?,
            pull,
            plugin_dir: std::env::var_os("DECYRA_PLUGIN_DIR").map(PathBuf::from),
            plugin_sync: plugin_sync()?,
            artifacts: artifacts(&cache)?,
        }
        .with_env_ports()
        .exposure_checked()
    }

    /// Refuses `DECYRA_ENABLE_RUN` without `DECYRA_ADMIN_TOKEN` unless the
    /// admin endpoints listen on loopback only (`DECYRA_ADMIN_LISTEN`, or
    /// `DECYRA_LISTEN` without one): the run endpoints execute pipelines
    /// with any input.
    ///
    /// # Errors
    /// Run enabled, no token, admin endpoints reachable from outside.
    pub fn exposure_checked(self) -> Result<Self> {
        if let Some(token) = &self.admin_token {
            anyhow::ensure!(
                !token.trim().is_empty(),
                "DECYRA_ADMIN_TOKEN must not be blank"
            );
        }
        let loopback = self.admin_listen.unwrap_or(self.listen).ip().is_loopback();
        anyhow::ensure!(
            !self.enable_run || self.admin_token.is_some() || loopback,
            "DECYRA_ENABLE_RUN=true needs DECYRA_ADMIN_TOKEN, or DECYRA_ADMIN_LISTEN on a loopback address"
        );
        Ok(self)
    }
}

/// The multi-threaded runtime of the process. Blocking work (file reads,
/// name lookups not served by the cache) gets at most
/// `DECYRA_BLOCKING_THREADS` threads (default 64, Tokio's own is 512).
pub fn tokio_runtime() -> Result<tokio::runtime::Runtime> {
    let blocking: usize = optional("DECYRA_BLOCKING_THREADS", "64")?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(blocking.max(1))
        .build()
        .context("start the runtime")
}

/// Calls to other systems, process wide: how many calls cut off at their
/// deadline may finish in the background (`DECYRA_LATE_CALLS`, default
/// 1024, 0 = off) and how long resolved names are kept
/// (`DECYRA_DNS_TTL_SECONDS`, default 30, 0 = resolve every time).
pub fn configure_dependencies() -> Result<()> {
    let default_late = decyra_sdk::late::DEFAULT_LIMIT.to_string();
    decyra_sdk::late::configure(optional("DECYRA_LATE_CALLS", &default_late)?);
    let default_ttl = decyra_sdk::dns::DEFAULT_TTL.as_secs().to_string();
    let ttl: u64 = optional("DECYRA_DNS_TTL_SECONDS", &default_ttl)?;
    decyra_sdk::dns::configure(Duration::from_secs(ttl));
    Ok(())
}

/// The artifact settings alone (`decyra artifacts`).
pub(crate) fn artifacts_from_env() -> Result<decyra_artifacts::Settings> {
    artifacts(&optional::<PathBuf>(
        "DECYRA_CACHE_DIR",
        "/tmp/decyra-cache",
    )?)
}

/// `DECYRA_ARTIFACTS` (`s3://bucket/prefix` or `file:///dir`) with
/// `…_REGION` and `…_ENDPOINT`; the cache below `DECYRA_CACHE_DIR` unless
/// `DECYRA_ARTIFACT_CACHE_DIR` says otherwise.
fn artifacts(cache: &std::path::Path) -> Result<decyra_artifacts::Settings> {
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let store = set("DECYRA_ARTIFACTS").map(|location| decyra_artifacts::StoreSettings {
        location,
        region: set("DECYRA_ARTIFACTS_REGION"),
        endpoint: set("DECYRA_ARTIFACTS_ENDPOINT"),
    });
    let keep: u64 = optional("DECYRA_WORKBENCH_ARTIFACT_KEEP_SECONDS", "3600")?;
    Ok(decyra_artifacts::Settings {
        store,
        cache: set("DECYRA_ARTIFACT_CACHE_DIR")
            .map_or_else(|| cache.join("artifacts"), PathBuf::from),
        keep_recent: Duration::from_secs(keep),
        max_inflated: optional("DECYRA_MAX_INFLATED_BYTES", "1073741824")?,
        max_bytes: optional("DECYRA_ARTIFACT_CACHE_MAX_BYTES", cache_bound())?,
    })
}

/// A workbench keeps objects nobody names for later drafts (2 GiB); a
/// server keeps only what its revisions need.
fn cache_bound() -> &'static str {
    if std::env::var_os("DECYRA_WORKBENCH_LISTEN").is_some() {
        "2147483648"
    } else {
        "0"
    }
}

fn workbench() -> Result<Option<crate::workbench::WorkbenchSettings>> {
    let Ok(listen) = std::env::var("DECYRA_WORKBENCH_LISTEN") else {
        return Ok(None);
    };
    let token = required("DECYRA_WORKBENCH_TOKEN")?;
    anyhow::ensure!(
        !token.trim().is_empty(),
        "DECYRA_WORKBENCH_TOKEN must not be blank"
    );
    let max_body = crate::workbench::DEFAULT_MAX_BODY_BYTES.to_string();
    Ok(Some(crate::workbench::WorkbenchSettings {
        listen: listen.parse().context("DECYRA_WORKBENCH_LISTEN")?,
        token,
        max_body_bytes: optional("DECYRA_WORKBENCH_MAX_BODY_BYTES", &max_body)?,
        drafts: optional(
            "DECYRA_WORKBENCH_DRAFTS",
            &crate::workbench::DEFAULT_DRAFTS.to_string(),
        )?,
    }))
}

fn stats() -> Result<Option<crate::stats::StatsSettings>> {
    let Ok(url) = std::env::var("DECYRA_STATS_URL") else {
        return Ok(None);
    };
    Ok(Some(crate::stats::StatsSettings {
        url,
        table: optional("DECYRA_STATS_TABLE", "decyra_node_stats")?,
        user: std::env::var("DECYRA_STATS_USER").ok(),
        password: std::env::var("DECYRA_STATS_PASSWORD").ok(),
        flush_every: Duration::from_millis(optional("DECYRA_STATS_FLUSH_MS", "5000")?),
    }))
}

/// `DECYRA_TLS_RELOAD_SECONDS`, `0` = never.
fn tls_reload_every() -> Result<Option<Duration>> {
    let seconds: u64 = optional("DECYRA_TLS_RELOAD_SECONDS", "60")?;
    Ok((seconds > 0).then(|| Duration::from_secs(seconds)))
}

fn required(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} must be set"))
}

/// Raised for job servers; bounded so a typo cannot make them huge. `0`
/// means no limit (Rhai's meaning): with a size limit Rhai measures the
/// whole value after each change, so building a list of 40'000 pairs
/// takes 2.6 s instead of 8 ms. Job servers that build large lists use `0`
/// and rely on the node deadline.
fn script_limits() -> Result<decyra_sdk::ScriptLimits> {
    let limits = decyra_sdk::ScriptLimits {
        operations: optional("DECYRA_SCRIPT_MAX_OPERATIONS", "50000000")?,
        string_bytes: optional("DECYRA_SCRIPT_MAX_STRING_BYTES", "1048576")?,
        items: optional("DECYRA_SCRIPT_MAX_ITEMS", "100000")?,
        call_levels: optional("DECYRA_SCRIPT_MAX_CALL_LEVELS", "32")?,
        expr_depth: optional("DECYRA_SCRIPT_MAX_EXPR_DEPTH", "128")?,
    };
    let within = limits.operations <= 100_000_000_000
        && limits.string_bytes <= 256 << 20
        && limits.items <= 10_000_000;
    anyhow::ensure!(
        within,
        "DECYRA_SCRIPT_MAX_*: at most 1e11 operations, 256 MiB, 10 million items"
    );
    // Depth is checked recursively on the thread's stack: a bound, never "no limit".
    let depths = (1..=256).contains(&limits.call_levels) && (2..=512).contains(&limits.expr_depth);
    anyhow::ensure!(
        depths,
        "DECYRA_SCRIPT_MAX_CALL_LEVELS: 1 to 256; DECYRA_SCRIPT_MAX_EXPR_DEPTH: 2 to 512"
    );
    Ok(limits)
}

fn optional<T>(name: &str, default: &str) -> Result<T>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    let text = std::env::var(name).unwrap_or_else(|_| default.to_owned());
    text.parse()
        .with_context(|| format!("{name}: invalid value '{text}'"))
}
