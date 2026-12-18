//! Connections of a revision: one per datasource, opened by the module of
//! its type, then put behind its cache where one is configured, and behind
//! its encryption (outside the cache: copies are encrypted too).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use decyra_model::Bundle;
use decyra_model::datasource::{Access, CacheSpec};
use decyra_sdk::{Connection, Connections, Registry};
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;

use crate::cached::CachedStore;
use crate::metrics::Cache;
use crate::secrets::Secrets;

/// Marks a revision that failed because its datasources could not be
/// connected (a service briefly down, a token endpoint not up yet): unlike a
/// broken bundle it is tried again, not remembered as bad.
/// Shows the underlying error unchanged.
#[derive(Debug)]
pub(crate) struct Unconnected(pub anyhow::Error);

impl std::fmt::Display for Unconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for Unconnected {}

/// One connection per datasource, opened by the module of its type, then
/// put behind its cache where one is configured.
pub(crate) async fn connect(
    bundle: &Bundle,
    registry: &Registry,
    secrets: &Secrets,
    counts: &Family<Cache, Counter>,
) -> Result<Connections> {
    let mut connections = opened(bundle, registry, secrets).await?;
    for (name, datasource) in &bundle.datasources {
        if let Some(spec) = &datasource.spec.cache {
            let cached = with_cache(name, spec, &connections, counts)
                .map_err(|e| anyhow!("datasource '{name}': {e}"))?;
            connections.insert(name.clone(), cached);
        }
    }
    crate::encryption::encrypt(bundle, secrets, &mut connections)?;
    Ok(connections)
}

/// One connection per datasource, without caches (a simulation must not
/// fill a cache that live traffic reads).
pub(crate) async fn open(
    bundle: &Bundle,
    registry: &Registry,
    secrets: &Secrets,
) -> Result<Connections> {
    let mut connections = opened(bundle, registry, secrets).await?;
    crate::encryption::encrypt(bundle, secrets, &mut connections)?;
    Ok(connections)
}

/// One connection per datasource as its module opens it.
async fn opened(bundle: &Bundle, registry: &Registry, secrets: &Secrets) -> Result<Connections> {
    let mut connections = Connections::default();
    let files = |path: &str| bundle.bytes(path);
    let paths = || {
        let text = bundle.files.keys().map(String::as_str);
        text.chain(bundle.binaries.keys().map(String::as_str))
            .collect()
    };
    let assigned: std::collections::BTreeMap<&str, Vec<String>> = (bundle.datasources.keys())
        .filter_map(|name| Some((name.as_str(), bundle.assigned_lists(name)?)))
        .collect();
    for (name, datasource) in &bundle.datasources {
        let cx = decyra_sdk::ConnectCx::new(&files)
            .with_paths(&paths)
            .named(name);
        let cx = match assigned.get(name.as_str()) {
            Some(lists) => cx.with_lists(lists),
            None => cx,
        };
        let kind = &datasource.spec.kind;
        let module = registry
            .datasource_type(kind)
            .ok_or_else(|| anyhow!("datasource '{name}': no module provides type '{kind}'"))?;
        let connection = module
            .connect(
                &secrets
                    .resolve(&datasource.spec.config)
                    .map_err(|e| anyhow!("datasource '{name}': {e}"))?,
                &cx,
            )
            .await
            .map_err(|e| anyhow!("datasource '{name}': {e}"))?;
        connections.insert(
            name.clone(),
            guarded(name, datasource.spec.access, connection),
        );
    }
    Ok(connections)
}

/// `connection`, refusing writes when the datasource is `readOnly`.
fn guarded(name: &str, access: Access, connection: Connection) -> Connection {
    match access {
        Access::ReadOnly => crate::read_only::guard(name, connection),
        Access::ReadWrite => connection,
    }
}

/// Warns about a cache server without memory limit or eviction (counted as
/// `misconfigured`). In the background: the cache may be down at start; the
/// check waits at most `pauseMillis`.
fn check_setup(
    name: &str,
    cache: Arc<dyn decyra_sdk::RecordCache>,
    spec: &CacheSpec,
    counts: &Family<Cache, Counter>,
) {
    let labels = Cache {
        datasource: name.to_owned(),
        result: "misconfigured",
    };
    let (cache_name, counts) = (spec.datasource_ref.clone(), counts.clone());
    let deadline = std::time::Instant::now() + Duration::from_millis(spec.pause_millis);
    tokio::spawn(async move {
        match cache.check(deadline).await {
            Ok(problems) => {
                for problem in problems {
                    tracing::warn!(datasource = %labels.datasource, cache = %cache_name, %problem, "cache setup");
                    counts.get_or_create(&labels).inc();
                }
            }
            Err(error) => tracing::info!(cache = %cache_name, %error, "cache setup not checked"),
        }
    });
}

/// The connection of `name` with its store behind the cache of `spec`.
fn with_cache(
    name: &str,
    spec: &CacheSpec,
    connections: &Connections,
    counts: &Family<Cache, Counter>,
) -> Result<Connection> {
    let mut connection = connections.get(name).cloned().unwrap_or_default();
    let store = connection
        .state
        .clone()
        .ok_or_else(|| anyhow!("no state store to cache"))?;
    if !store.capabilities().versioned {
        return Err(anyhow!(
            "a cache needs a versioned store (set versionField)"
        ));
    }
    let cache = connections
        .get(&spec.datasource_ref)
        .filter(|_| spec.datasource_ref != name)
        .and_then(|c| c.cache.clone())
        .ok_or_else(|| anyhow!("cache '{}' offers no record cache", spec.datasource_ref))?;
    check_setup(name, cache.clone(), spec, counts);
    connection.state = Some(Arc::new(CachedStore {
        name: name.to_owned(),
        store,
        cache,
        ttl_seconds: spec.ttl_seconds,
        timeout: Duration::from_millis(spec.timeout_millis),
        pause: Duration::from_millis(spec.pause_millis),
        paused_until: std::sync::Mutex::default(),
        counts: counts.clone(),
    }));
    Ok(connection)
}
