//! Module `dynamodb`: a datasource offering a `StateStore` on `DynamoDB`,
//! with native `BatchGetItem`, conditional writes and atomic updates.

mod batch;
mod codec;
mod config;
mod expr;
mod observe;
mod store;
mod warm;

use std::sync::Arc;

use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};

pub use config::{DynamoConfig, Encoding, KeepWarm, KeyAttribute, KeySchema, KeyType};
pub use decyra_sdk::document;
pub use store::DynamoStore;

decyra_sdk::register!("dynamodb", register);

fn register(registry: &mut Registry) {
    registry.datasource(Dynamo);
}

struct Dynamo;

#[async_trait]
impl DatasourceType for Dynamo {
    fn kind(&self) -> &'static str {
        "dynamodb"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<DynamoConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: DynamoConfig = parse_config(config)?;
        config.keep_warm()?;
        let store = DynamoStore::connect(&config).await.named(cx.datasource());
        Ok(Connection {
            state: Some(Arc::new(store)),
            ..Connection::default()
        })
    }
}
