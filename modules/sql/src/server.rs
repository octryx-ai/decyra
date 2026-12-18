//! One pool of PostgreSQL connections per datasource: a statement runs in a
//! transaction that is read-only unless the step allows a write, with a
//! server-side statement timeout and a server-side row cap, and is measured
//! like every other call to another system.

use std::time::{Duration, Instant};

use deadpool_postgres::{Client, Manager, Pool};
use decyra_sdk::ops;
use futures_util::StreamExt as _;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde_json::{Map, Value};
use tokio_postgres::config::SslMode;
use tokio_postgres::types::Type;
use tokio_postgres::{Config, RowStream};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::PostgresConfig;
use crate::error::Failure;
use crate::params::Param;
use crate::value;

/// Upper bound of a pool size and of both timeouts.
const MAX_POOL_SIZE: usize = 1024;
const MAX_MILLIS: u64 = 600_000;

/// What one step asks the server for.
pub(crate) struct Query {
    /// The query with its parameters numbered.
    pub sql: String,
    /// The parameter names in the order of their numbers.
    pub names: Vec<String>,
    pub params: Map<String, Value>,
    pub limit: usize,
    pub write: bool,
}

pub(crate) struct Server {
    pool: Pool,
    /// Budget of one statement.
    timeout: Duration,
    /// The datasource's name (labels of its series).
    datasource: String,
}

impl Server {
    pub fn new(config: &PostgresConfig, datasource: &str) -> Result<Self, String> {
        check(config)?;
        let mut pg = Config::new();
        pg.host(&config.host)
            .port(config.port)
            .dbname(&config.database)
            .user(&config.user)
            .connect_timeout(Duration::from_millis(config.connect_timeout_millis))
            .ssl_mode(if config.tls {
                SslMode::Require
            } else {
                SslMode::Disable
            })
            // The server cancels a statement that outlives the budget, also
            // when its caller has stopped waiting.
            .options(format!(
                "-c statement_timeout={}",
                config.query_timeout_millis
            ));
        if let Some(password) = &config.password {
            pg.password(password);
        }
        let pool = Pool::builder(Manager::new(pg, tls(config.tls, config.tls_ca.as_deref())?))
            .max_size(config.pool_size)
            .build()
            .map_err(|e| format!("pool: {e}"))?;
        Ok(Self {
            pool,
            timeout: Duration::from_millis(config.query_timeout_millis),
            datasource: datasource.to_owned(),
        })
    }

    /// Runs `query` within the request budget and the execution's deadline,
    /// timed as `query` with the server's SQLSTATE (`postgres_<sqlstate>`),
    /// `timeout` or `error`. A call cut off there ends in the background, so
    /// its connection stays pooled.
    pub async fn query(&self, query: Query, deadline: Instant) -> Result<Vec<Value>, String> {
        let started = Instant::now();
        let until = deadline.min(started + self.timeout);
        let pool = self.pool.clone();
        let call = async move { run(&pool, &query).await };
        let result = decyra_sdk::late::finish(&self.datasource, "query", until, call).await;
        let code = match &result {
            None => Some("timeout".to_owned()),
            Some(Err(failure)) => Some(failure.code.clone()),
            Some(Ok(_)) => None,
        };
        ops::record_call(&self.datasource, "query", started, code.as_deref());
        match result {
            None => Err("timed out".to_owned()),
            Some(Err(failure)) => Err(failure.text),
            Some(Ok(rows)) => Ok(rows),
        }
    }
}

/// The bounds of the settings, with the field that is out of range.
fn check(config: &PostgresConfig) -> Result<(), String> {
    if config.host.is_empty() {
        return Err("host: give the server's host name or address".to_owned());
    }
    if config.port == 0 {
        return Err("port: between 1 and 65535".to_owned());
    }
    if config.pool_size == 0 || config.pool_size > MAX_POOL_SIZE {
        return Err(format!("poolSize: between 1 and {MAX_POOL_SIZE}"));
    }
    let timeouts = [
        ("connectTimeoutMillis", config.connect_timeout_millis),
        ("queryTimeoutMillis", config.query_timeout_millis),
    ];
    for (name, millis) in timeouts {
        if millis == 0 || millis > MAX_MILLIS {
            return Err(format!("{name}: between 1 and {MAX_MILLIS}"));
        }
    }
    Ok(())
}

/// The TLS connector of the pool: rustls on aws-lc with the system's root
/// certificates and those of `tlsCa`. The server's certificate must chain to
/// one of them and name the host. Without TLS the connector is never used
/// (`ssl_mode` disables it), so no certificates are needed.
fn tls(on: bool, ca: Option<&str>) -> Result<MakeRustlsConnect, String> {
    let mut roots = rustls::RootCertStore::empty();
    if on {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if let Some(pem) = ca {
            let (added, _) = roots.add_parsable_certificates(ca_certificates(pem)?);
            if added == 0 {
                return Err("tlsCa: no usable CA certificate in it".to_owned());
            }
        }
        if roots.is_empty() {
            return Err(
                "tls: no system CA certificates found; give the server's CA as tlsCa".to_owned(),
            );
        }
    } else if ca.is_some() {
        return Err("tlsCa: only with tls: true".to_owned());
    }
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(MakeRustlsConnect::new(config))
}

/// The certificates of a PEM text; at least one, and nothing else broken.
fn ca_certificates(pem: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let certs = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("tlsCa: not PEM certificates ({e})"))?;
    if certs.is_empty() {
        return Err("tlsCa: no -----BEGIN CERTIFICATE----- block".to_owned());
    }
    Ok(certs)
}

/// SQLSTATEs of a prepared statement the server no longer accepts: its
/// result type changed with the schema (0A000, "cached plan must not change
/// result type"), or it no longer exists (26000).
const STALE: [&str; 2] = ["postgres_0A000", "postgres_26000"];

/// One statement on a connection of the pool. Statements are prepared once
/// per connection and reused; after a schema change the connection forgets
/// them and the statement runs once more, prepared anew. The failed attempt
/// wrote nothing: its transaction was aborted.
async fn run(pool: &Pool, query: &Query) -> Result<Vec<Value>, Failure> {
    let mut client = pool.get().await.map_err(|e| Failure::pool(&e))?;
    match once(&mut client, query).await {
        Err(failure) if STALE.contains(&failure.code.as_str()) => {
            client.statement_cache.clear();
            once(&mut client, query).await
        }
        answer => answer,
    }
}

/// The statement in its transaction: read-only unless the step allows a
/// write, and at most `limit + 1` rows from the server.
async fn once(client: &mut Client, query: &Query) -> Result<Vec<Value>, Failure> {
    let tx = client
        .build_transaction()
        .read_only(!query.write)
        .start()
        .await
        .map_err(|e| Failure::server(&e))?;
    // Untyped parameters: the server takes the type from the context and
    // reads each value with the input function of that type.
    let types = vec![Type::UNKNOWN; query.names.len()];
    let statement = tx
        .prepare_typed_cached(&query.sql, &types)
        .await
        .map_err(|e| Failure::server(&e))?;
    let params = values(&query.names, &query.params)?;
    let portal = tx
        .bind_raw(&statement, params)
        .await
        .map_err(|e| Failure::server(&e))?;
    let stream = tx
        .query_portal_raw(&portal, max_rows(query.limit))
        .await
        .map_err(|e| Failure::server(&e))?;
    let rows = collect(stream, query.limit).await?;
    // The portal and the statement are closed before the transaction ends.
    drop((portal, statement));
    let ended = if query.write {
        tx.commit().await
    } else {
        tx.rollback().await
    };
    ended.map_err(|e| Failure::server(&e))?;
    Ok(rows)
}

/// The rows of the stream as objects; one row more than `limit` means the
/// query returned more rows than the step allows.
async fn collect(stream: RowStream, limit: usize) -> Result<Vec<Value>, Failure> {
    let mut stream = Box::pin(stream);
    let mut rows = Vec::new();
    while let Some(row) = stream.next().await {
        let row = row.map_err(|e| Failure::server(&e))?;
        if rows.len() == limit {
            let more = format!("the query returned more than {limit} rows (limit)");
            return Err(Failure::refused(more));
        }
        rows.push(value::row(&row).map_err(Failure::refused)?);
    }
    Ok(rows)
}

/// The values of the named parameters in the order of their numbers: a
/// text, a number, a boolean, null, or a list or record (as its JSON text).
fn values<'a>(names: &[String], params: &'a Map<String, Value>) -> Result<Vec<Param<'a>>, Failure> {
    names
        .iter()
        .map(|name| {
            let value = params
                .get(name)
                .ok_or_else(|| Failure::refused(format!("params: no value for ${name}")))?;
            Ok(Param(value))
        })
        .collect()
}

/// How many rows the server sends at most: one more than `limit`, to see
/// that there are more.
fn max_rows(limit: usize) -> i32 {
    i32::try_from(limit.saturating_add(1)).unwrap_or(i32::MAX)
}
