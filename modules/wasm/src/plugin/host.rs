//! The capabilities a plugin instance reaches, each only as granted: shared
//! tables, sources (datasources by key), HTTP to allowed URL prefixes,
//! secrets as handles, and the host's mathematics.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_model::plugin::HttpGrant;
use decyra_sdk::StateStore;
use decyra_sdk::contract::ValueType;
use serde_json::Value;

use super::bindings::{Failure, Node, decyra::plugin as wit};
use super::tables::{Cell, Table};
use super::value::{from_nodes, to_nodes};
use crate::limits::Limiter;

/// Largest HTTP answer a plugin gets.
const MAX_BODY: usize = 4 << 20;

/// What one step's calls may reach.
#[derive(Default)]
pub(crate) struct Access {
    /// Table name the plugin opens → table; the position is the handle.
    pub tables: Vec<(String, Arc<Table>)>,
    pub sources: Vec<(String, Arc<dyn StateStore>)>,
    /// Base URLs, parsed at load.
    pub http: Vec<HttpGrant>,
    /// Secret name → value.
    pub secrets: Vec<(String, String)>,
}

/// The data of a plugin instance's store; `access` and `deadline` are set
/// before each call.
pub(crate) struct State {
    pub access: Arc<Access>,
    pub runtime: Option<tokio::runtime::Handle>,
    pub deadline: Instant,
    pub handed: Vec<usize>,
    pub limiter: Limiter,
}

fn failure(code: &str, message: impl Into<String>) -> Failure {
    Failure {
        code: code.to_owned(),
        message: message.into(),
    }
}

fn not_granted(kind: &str, name: &str) -> Failure {
    failure(
        "not-granted",
        format!("{kind}:{name} is not granted to this plugin"),
    )
}

impl State {
    fn table(&self, table: u32) -> Option<&Table> {
        self.access
            .tables
            .get(table as usize)
            .map(|(_, t)| t.as_ref())
    }

    fn vector(&self, table: u32, row: u32, column: u32) -> Option<&[f64]> {
        match self.table(table)?.cell(row, column)? {
            Cell::Vector(v) => Some(v),
            _ => None,
        }
    }

    fn block_on<F: Future>(&self, future: F) -> Result<F::Output, Failure> {
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| failure("internal", "no runtime"))?;
        Ok(runtime.block_on(future))
    }

    fn source(&self, name: &str) -> Result<&Arc<dyn StateStore>, Failure> {
        let found = self.access.sources.iter().find(|(n, _)| n == name);
        found
            .map(|(_, s)| s)
            .ok_or_else(|| not_granted("source", name))
    }
}

impl wit::types::Host for State {}

impl wit::tables::Host for State {
    fn open(&mut self, name: String) -> Result<u32, Failure> {
        let at = self.access.tables.iter().position(|(n, _)| *n == name);
        at.and_then(|at| u32::try_from(at).ok())
            .ok_or_else(|| not_granted("table", &name))
    }

    fn column(&mut self, table: u32, name: String) -> Option<u32> {
        self.table(table)?.column(&name)
    }

    fn row(&mut self, table: u32, key: String) -> Option<u32> {
        self.table(table)?.row(&key)
    }

    fn number(&mut self, table: u32, row: u32, column: u32) -> Option<f64> {
        match self.table(table)?.cell(row, column)? {
            Cell::Number(x) => Some(*x),
            _ => None,
        }
    }

    fn text(&mut self, table: u32, row: u32, column: u32) -> Option<String> {
        match self.table(table)?.cell(row, column)? {
            Cell::Text(t) => Some(t.clone()),
            _ => None,
        }
    }

    fn length(&mut self, table: u32, row: u32, column: u32) -> Option<u32> {
        self.vector(table, row, column)
            .and_then(|v| u32::try_from(v.len()).ok())
    }

    fn element(&mut self, table: u32, row: u32, column: u32, index: u32) -> Option<f64> {
        self.vector(table, row, column)?
            .get(index as usize)
            .copied()
    }

    fn rank(&mut self, table: u32, row: u32, column: u32, x: f64) -> Option<u32> {
        let v = self.vector(table, row, column)?;
        u32::try_from(v.partition_point(|k| *k <= x)).ok()
    }

    fn get(&mut self, table: u32, row: u32) -> Vec<Node> {
        let Some(t) = self.table(table) else {
            return vec![Node::Absent];
        };
        let record = t.cells(row).iter().map(|(c, cell)| {
            let value = match cell {
                Cell::Number(x) => serde_json::json!(x),
                Cell::Text(s) => Value::String(s.clone()),
                Cell::Vector(v) => serde_json::json!(v),
            };
            (t.column_name(*c).to_owned(), value)
        });
        to_nodes(&Value::Object(record.collect()), ValueType::Record).unwrap_or_default()
    }
}

impl wit::source::Host for State {
    fn read(&mut self, source: String, key: String) -> Result<Option<Vec<Node>>, Failure> {
        let store = Arc::clone(self.source(&source)?);
        let found = self.block_on(store.get(&Value::String(key), self.deadline))?;
        let record = found.map_err(|e| failure("source-failed", e.to_string()))?;
        record
            .map(|r| to_nodes(&r.value, ValueType::Any).map_err(|e| failure("internal", e)))
            .transpose()
    }

    fn write(&mut self, source: String, key: String, data: Vec<Node>) -> Result<(), Failure> {
        let store = Arc::clone(self.source(&source)?);
        let value = from_nodes(&data).map_err(|e| failure("invalid-value", e))?;
        let key = Value::String(key);
        let written = store.put(
            &key,
            &value,
            None,
            decyra_sdk::Stamp::default(),
            self.deadline,
        );
        self.block_on(written)?
            .map_err(|e| failure("source-failed", e.to_string()))?;
        Ok(())
    }
}

impl wit::secret::Host for State {
    fn get(&mut self, name: String) -> Result<u32, Failure> {
        let at = self.access.secrets.iter().position(|(n, _)| *n == name);
        let at = at.ok_or_else(|| not_granted("secret", &name))?;
        self.handed.push(at);
        Ok(u32::try_from(self.handed.len() - 1).unwrap_or(u32::MAX))
    }
}

impl wit::http::Host for State {
    fn send(&mut self, request: wit::http::Request) -> Result<wit::http::Response, Failure> {
        // Checked on the parsed URL that is then sent: a text prefix would
        // let `https://api.x.com.evil.net/` or `https://api.x.com@evil.net/` pass.
        let url = reqwest::Url::parse(&request.url)
            .map_err(|e| failure("invalid-request", e.to_string()))?;
        if !self.access.http.iter().any(|grant| grant.allows(&url)) {
            return Err(not_granted("http", &request.url));
        }
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|e| failure("invalid-request", e.to_string()))?;
        let left = self.deadline.saturating_duration_since(Instant::now());
        let timeout = left.min(Duration::from_millis(u64::from(request.timeout_ms)));
        let mut builder = client()
            .request(method, url)
            .timeout(timeout)
            .body(request.body);
        for header in request.headers {
            let value = match header.value {
                wit::http::HeaderValue::Plain(v) => v,
                wit::http::HeaderValue::Secret(handle) => self.secret(handle)?,
            };
            builder = builder.header(header.name, value);
        }
        self.block_on(answer(builder))?
    }
}

impl State {
    fn secret(&self, handle: u32) -> Result<String, Failure> {
        let at = self
            .handed
            .get(handle as usize)
            .ok_or_else(|| failure("invalid-secret", "unknown handle"))?;
        Ok(self.access.secrets[*at].1.clone())
    }
}

async fn answer(builder: reqwest::RequestBuilder) -> Result<wit::http::Response, Failure> {
    let sent = builder
        .send()
        .await
        .map_err(|e| failure("http-failed", e.without_url().to_string()))?;
    let status = sent.status().as_u16();
    let headers = (sent.headers().iter())
        .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
        .collect();
    let body = sent
        .bytes()
        .await
        .map_err(|e| failure("http-failed", e.without_url().to_string()))?;
    if body.len() > MAX_BODY {
        return Err(failure("http-failed", "answer larger than 4 MB"));
    }
    Ok(wit::http::Response {
        status,
        headers,
        body: body.to_vec(),
    })
}

fn client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    // No redirects: a granted target must not send the plugin elsewhere.
    CLIENT.get_or_init(|| {
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        client.build().unwrap_or_default()
    })
}

impl wit::math::Host for State {
    fn ln(&mut self, x: f64) -> f64 {
        x.ln()
    }

    fn log1p(&mut self, x: f64) -> f64 {
        x.ln_1p()
    }

    fn exp(&mut self, x: f64) -> f64 {
        x.exp()
    }
}
