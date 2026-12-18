//! Module `sql`: datasource `postgres` (a pool of connections to one
//! PostgreSQL database) and node `sql`, which runs one statement in a
//! transaction and maps its rows to JSON values. Values reach the server
//! only as bind parameters, never inside SQL text; the transaction is
//! read-only unless the step says `write: true`.

mod error;
mod node;
mod params;
mod server;
mod value;

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use crate::server::Server;

decyra_sdk::register!("sql", register);

fn register(registry: &mut Registry) {
    registry.datasource(Postgres);
    registry.node(node::SqlType);
}

struct Postgres;

/// Datasource config of type `postgres`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PostgresConfig {
    /// Host name or address of the server.
    host: String,
    /// Port of the server.
    #[serde(default = "default_port")]
    port: u16,
    /// Database of unqualified table names.
    database: String,
    /// Role the statements run as.
    user: String,
    /// Give it as `${secret:name}`.
    password: Option<String>,
    /// Connections the pool holds; a step waits for a free one.
    #[serde(default = "default_pool_size")]
    pool_size: usize,
    /// Budget for opening a connection.
    #[serde(default = "default_connect_timeout")]
    connect_timeout_millis: u64,
    /// Budget of one statement: the server cancels it, the step stops waiting.
    #[serde(default = "default_query_timeout")]
    query_timeout_millis: u64,
    /// TLS with the system's root certificates; `false` only for a server
    /// without TLS.
    #[serde(default = "default_tls")]
    tls: bool,
    /// Further CA certificates (PEM, one or more) trusted besides the
    /// system's, for a server whose certificate a private CA signed (e.g.
    /// Amazon RDS); give it as `${secret:name}` or `${setting:name}`.
    tls_ca: Option<String>,
}

fn default_port() -> u16 {
    5432
}

fn default_pool_size() -> usize {
    10
}

fn default_connect_timeout() -> u64 {
    5_000
}

fn default_query_timeout() -> u64 {
    10_000
}

fn default_tls() -> bool {
    true
}

#[async_trait]
impl DatasourceType for Postgres {
    fn kind(&self) -> &'static str {
        "postgres"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<PostgresConfig>()
    }

    /// Checks the config and builds the pool; the first request opens a
    /// connection, so a server that is down does not reject the revision.
    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: PostgresConfig = parse_config(config)?;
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
        .ok_or_else(|| format!("datasource '{name}' is not of type postgres"))
}
