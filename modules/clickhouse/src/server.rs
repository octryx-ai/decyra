//! Requests to one server over the official client: JSON rows in and out,
//! values as server-side parameters. Errors carry the server's error code
//! and name only, because its message may quote row or parameter values.

use std::time::{Duration, Instant};

use clickhouse::error::Error;
use clickhouse::query::Query;
use serde::Serialize;
use serde::ser::Error as _;
use serde_json::{Map, Value};

use crate::ClickHouseConfig;

pub(crate) struct Server {
    client: clickhouse::Client,
    timeout: Duration,
    /// The datasource's name (labels of its series).
    datasource: String,
}

impl Server {
    pub fn new(config: &ClickHouseConfig, datasource: &str) -> Result<Self, String> {
        let mut client = crate::http::client()?.with_url(&config.url);
        if let Some(database) = &config.database {
            client = client.with_database(database);
        }
        if let Some(user) = &config.user {
            client = client.with_user(user);
        }
        if let Some(password) = &config.password {
            client = client.with_password(password);
        }
        for (name, value) in &config.settings {
            client = client.with_setting(name, setting_text(name, value)?);
        }
        Ok(Self {
            client,
            timeout: Duration::from_millis(config.timeout_millis),
            datasource: datasource.to_owned(),
        })
    }

    /// Sends `body` (JSON objects, one per line) with the `INSERT … FORMAT
    /// JSONEachRow` statement `sql` in one request.
    pub async fn insert(
        &self,
        sql: &str,
        body: &[u8],
        settings: &[(&str, String)],
        deadline: Instant,
    ) -> Result<(), String> {
        let insert = settings.iter().fold(
            self.client.insert_formatted_with(sql),
            |insert, (name, value)| insert.with_setting(*name, value),
        );
        let mut insert = insert.buffered_with_capacity(body.len());
        insert.write_buffered(body);
        let end = async move { insert.end().await };
        self.bounded("insert", deadline, end).await
    }

    /// The rows of a read-only statement as JSON objects. 64-bit integers
    /// come as numbers, or as text with `int64_as_text`, whatever the
    /// server's default.
    pub async fn query(
        &self,
        sql: &str,
        params: &Map<String, Value>,
        int64_as_text: bool,
        deadline: Instant,
    ) -> Result<Vec<Value>, String> {
        let quote = if int64_as_text { "1" } else { "0" };
        let query = self
            .statement(sql, params)
            .with_setting("output_format_json_quote_64bit_integers", quote);
        let fetch = async move { query.fetch_bytes("JSONEachRow")?.collect().await };
        let body = self.bounded("query", deadline, fetch).await?;
        body.split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).map_err(|e| format!("unexpected row: {e}")))
            .collect()
    }

    /// Runs a statement that returns nothing, e.g. `INSERT … SELECT`.
    pub async fn exec(
        &self,
        sql: &str,
        params: &Map<String, Value>,
        deadline: Instant,
    ) -> Result<(), String> {
        let query = self.statement(sql, params);
        self.bounded("exec", deadline, query.execute()).await
    }

    /// The SQL as written (no client-side `?` binding) with its parameters.
    fn statement(&self, sql: &str, params: &Map<String, Value>) -> Query {
        params
            .iter()
            .fold(self.client.query_raw(sql), |query, (name, value)| {
                query.param(name, Param { name, value })
            })
    }

    /// Runs `call` within the request budget and the execution's deadline,
    /// timed as `operation` with the server's error code
    /// (`clickhouse_<code>`), `timeout` or `error`. A call cut off there
    /// ends in the background, so its connection stays pooled.
    async fn bounded<T: Send + 'static>(
        &self,
        operation: &str,
        deadline: Instant,
        call: impl Future<Output = Result<T, Error>> + Send + 'static,
    ) -> Result<T, String> {
        let started = Instant::now();
        let until = deadline.min(started + self.timeout);
        let result = decyra_sdk::late::finish(&self.datasource, operation, until, call).await;
        let code = match &result {
            None => Some("timeout".to_owned()),
            Some(Err(Error::BadResponse(message))) => Some(code_of(message)),
            Some(Err(_)) => Some("error".to_owned()),
            Some(Ok(_)) => None,
        };
        decyra_sdk::ops::record_call(&self.datasource, operation, started, code.as_deref());
        result
            .ok_or_else(|| "timed out".to_owned())?
            .map_err(|e| describe(&e))
    }
}

/// A setting's value as the server takes it: text, a number or yes/no.
fn setting_text(name: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(on) => Ok(if *on { "1" } else { "0" }.to_owned()),
        _ => Err(format!(
            "settings.{name}: give text, a number or true/false"
        )),
    }
}

/// A JSON value as a server-side parameter: `null` as `\N`, a list as an
/// array. An object has no parameter form.
struct Param<'a> {
    name: &'a str,
    value: &'a Value,
}

impl Serialize for Param<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.value {
            Value::Null => serializer.serialize_none(),
            Value::Array(items) => serializer.collect_seq(items.iter().map(|value| Param {
                name: self.name,
                value,
            })),
            Value::Object(_) => Err(S::Error::custom(format!(
                "params.{}: an object is no parameter value",
                self.name
            ))),
            scalar => scalar.serialize(serializer),
        }
    }
}

/// The server's error code and name, or the client's error.
fn describe(error: &Error) -> String {
    match error {
        Error::BadResponse(message) => server_error(message),
        other => other.to_string(),
    }
}

/// `clickhouse_<code>` of a server error, `error` without one.
fn code_of(message: &str) -> String {
    let code = message
        .strip_prefix("Code: ")
        .and_then(|r| r.split('.').next());
    match code.filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit())) {
        Some(code) => format!("clickhouse_{code}"),
        None => "error".to_owned(),
    }
}

/// `Code: 60. DB::Exception: … (UNKNOWN_TABLE) (version …)` becomes
/// `server error 60 UNKNOWN_TABLE`; the message in between is dropped.
fn server_error(message: &str) -> String {
    let code = message
        .strip_prefix("Code: ")
        .and_then(|rest| rest.split('.').next())
        .filter(|code| !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit()));
    // The server ends a message with `(NAME)`, then optionally its version.
    let head = message
        .rsplit_once(" (version ")
        .map_or(message, |(head, _)| head);
    let name = head
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
        .map(|(_, name)| name)
        .filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        });
    match (code, name) {
        (Some(code), Some(name)) => format!("server error {code} {name}"),
        (Some(code), None) => format!("server error {code}"),
        _ => "server error without a code".into(),
    }
}
