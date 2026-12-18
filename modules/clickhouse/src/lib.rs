//! Module `clickhouse`: datasource `clickhouse` (the server's HTTP
//! interface) and nodes `clickhouse_insert`, `clickhouse_query` and
//! `clickhouse_exec`. Values reach the server only as JSON rows or as
//! server-side query parameters (`{name:Type}`), never inside SQL text.

mod batch;
mod http;
mod insert;
mod insert_sql;
mod server;
mod statement;

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use crate::server::Server;

decyra_sdk::register!("clickhouse", register);

fn register(registry: &mut Registry) {
    registry.datasource(ClickHouse);
    registry.node(insert::InsertType);
    registry.node(statement::QueryType);
    registry.node(statement::ExecType);
}

struct ClickHouse;

/// Datasource config of type `clickhouse`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClickHouseConfig {
    /// HTTP interface, e.g. `http://localhost:8123`.
    url: String,
    /// Database of unqualified table names; the user's default otherwise.
    database: Option<String>,
    /// The server's `default` user otherwise.
    user: Option<String>,
    /// Give it as `${secret:name}`.
    password: Option<String>,
    /// Budget per request; the execution's deadline applies as well.
    #[serde(default = "default_timeout")]
    timeout_millis: u64,
    /// Server settings for every request, e.g. `async_insert_busy_timeout_ms:
    /// 200`; a node's own settings win.
    #[serde(default)]
    settings: std::collections::BTreeMap<String, Value>,
}

fn default_timeout() -> u64 {
    10_000
}

#[async_trait]
impl DatasourceType for ClickHouse {
    fn kind(&self) -> &'static str {
        "clickhouse"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ClickHouseConfig>()
    }

    /// Checks the config only; the first request opens the connection.
    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: ClickHouseConfig = parse_config(config)?;
        if !config.url.starts_with("http://") && !config.url.starts_with("https://") {
            return Err("url: give the HTTP interface, e.g. http://localhost:8123".into());
        }
        Ok(Connection {
            native: vec![Arc::new(Server::new(&config, cx.datasource())?)],
            ..Connection::default()
        })
    }
}

/// The server behind datasource `name`, for the nodes of this module.
fn server(cx: &CompileCx<'_>, name: &str) -> Result<Arc<Server>, String> {
    cx.connection(name)?
        .native::<Server>()
        .ok_or_else(|| format!("datasource '{name}' is not of type clickhouse"))
}
