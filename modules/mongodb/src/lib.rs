//! Module `mongodb`: a datasource offering a versioned `StateStore` on
//! MongoDB, self-hosted (`mongodb://`, replica set, own CA) or Atlas
//! (`mongodb+srv://`). Document: `{_id, value, version, updated_at?,
//! expires_at?}`; `expires_at` is a date, so a TTL index
//! (`expireAfterSeconds: 0`) can remove expired documents. Until then reads
//! treat them as missing.

mod batch;
mod filters;
mod indexes;
mod layout;
mod lease;
mod observe;
mod store;
mod update;

use std::sync::Arc;

use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;

pub use store::MongoStore;

decyra_sdk::register!("mongodb", register);

fn register(registry: &mut Registry) {
    registry.datasource(Mongo);
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MongoConfig {
    /// `mongodb://host1,host2/?replicaSet=rs0` (self-hosted) or
    /// `mongodb+srv://cluster.example.net/` (Atlas). Connection options go in
    /// the URI: `tls=true`, `tlsCAFile=/etc/decyra/ca.pem` (own CA),
    /// `authSource`, `maxPoolSize`, `readPreference`, `appName` …; the
    /// password from a secret (`${secret:…}`).
    pub uri: String,
    /// The database the collection is in.
    pub database: String,
    /// Collection; `{field}` placeholders take values from the key object,
    /// e.g. `profiles-{tenant}` for one collection per tenant.
    pub collection: String,
    /// With an object key: the field that is `_id` (e.g. `pk`); without it
    /// the whole key as JSON.
    pub id_field: Option<String>,
    /// How the value is stored: `bson` (default, readable in the database)
    /// or `zstd` (the binary document format `dynamodb` writes: smaller,
    /// cheaper to read for large values).
    #[serde(default)]
    pub encoding: MongoEncoding,
    /// Create the TTL index on `expires_at` at start (`expireAfterSeconds:
    /// 0`), so expired documents go away; needs a collection without
    /// placeholders and the `createIndex` right.
    #[serde(default)]
    pub expiry_index: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MongoEncoding {
    #[default]
    Bson,
    Zstd,
}

struct Mongo;

#[async_trait]
impl DatasourceType for Mongo {
    fn kind(&self) -> &'static str {
        "mongodb"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<MongoConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: MongoConfig = parse_config(config)?;
        let store = MongoStore::connect(&config).await?.named(cx.datasource());
        Ok(Connection {
            state: Some(Arc::new(store)),
            ..Connection::default()
        })
    }
}
