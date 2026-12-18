//! Module `redis`: a datasource offering a versioned `StateStore` on a
//! Redis-compatible server (tested with Valkey, BSD-3). One hash per key:
//! `v` (JSON or zstd document), `ver` (version), `upd` (optional); expiry
//! via `EXPIREAT`. Every state role works on it: profiles, take, counters,
//! leases.
//! The same datasource can serve as `cache` of another one, offers
//! short-lived state as nodes (counters, hashes, due items, claims, seen
//! marks, plain reads) and holds pending profile contributions (`pending`).

mod cache;
mod ops;
mod pending;
mod scripts;
mod store;
mod timed;
mod write;

use std::any::Any;
use std::sync::Arc;

// The aws-lc crypto provider for `rediss://` connections.
use rustls as _;

use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;

pub use pending::{DUE, ENTRY, PendingAdd, Taken, Which};
pub use store::RedisStore;

decyra_sdk::register!("redis", register);

fn register(registry: &mut Registry) {
    registry.datasource(Redis);
    ops::register(registry);
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RedisConfig {
    /// e.g. `redis://host:6379/0` or `rediss://…` for TLS.
    pub url: String,
    /// Prepended to every key, e.g. `profiles:`.
    #[serde(default)]
    pub key_prefix: String,
    /// Start without the server and connect on first use (for a `cache`:
    /// while it is down, reads go to the cached datasource).
    #[serde(default)]
    pub lazy_connect: bool,
    /// How values are written: `json` (default, readable with `HGET`) or
    /// `zstd` (the binary document format: smaller, less to transfer).
    /// Reads take either, so a datasource can switch.
    #[serde(default)]
    pub encoding: RedisEncoding,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RedisEncoding {
    #[default]
    Json,
    Zstd,
}

struct Redis;

#[async_trait]
impl DatasourceType for Redis {
    fn kind(&self) -> &'static str {
        "redis"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<RedisConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: RedisConfig = parse_config(config)?;
        let store = Arc::new(RedisStore::connect_named(&config, cx.datasource()).await?);
        Ok(Connection {
            state: Some(store.clone()),
            cache: Some(store.clone()),
            native: vec![store as Arc<dyn Any + Send + Sync>],
            ..Connection::default()
        })
    }
}
