//! Module `memory`: an in-process state store for tests and local runs.
//! Not durable and not shared between processes.

mod store;

use std::sync::Arc;

use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;

pub use store::MemoryStore;

decyra_sdk::register!("memory", register);

fn register(registry: &mut Registry) {
    registry.datasource(Memory);
}

struct Memory;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MemoryConfig {}

#[async_trait]
impl DatasourceType for Memory {
    fn kind(&self) -> &'static str {
        "memory"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<MemoryConfig>()
    }

    async fn connect(&self, config: &Config, _cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let MemoryConfig {} = parse_config(config)?;
        Ok(Connection {
            state: Some(Arc::new(MemoryStore::default())),
            ..Connection::default()
        })
    }
}
