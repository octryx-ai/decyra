//! `clickhouse_insert`: the rows of one execution in one request, as JSON
//! (`JSONEachRow`). With `dedupToken` the server drops an insert it has
//! seen with the same token, e.g. of a redelivered event; the table must
//! keep a deduplication log (`non_replicated_deduplication_window` on a
//! plain `MergeTree`, on by default on a replicated one). With `input`
//! and `expressions` the server stores SQL on the row's fields, e.g.
//! `cityHash64(search_value)` (`insert_sql.rs`). With `batch` the rows of
//! many executions go out in one request (`batch.rs`).

use std::collections::BTreeMap;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::batch::{BatchConfig, Batcher};
use crate::insert_sql::insert_sql;
use crate::server::Server;

pub struct InsertType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InsertConfig {
    /// The store of type `clickhouse` written to.
    datasource_ref: String,
    /// `name` or `database.name`.
    table: String,
    /// One object or a list of objects: column to value.
    rows: Value,
    /// Same token, same insert: the server keeps only the first one.
    dedup_token: Option<Value>,
    /// Batched by the server (`async_insert`); still waits until written.
    #[serde(default, rename = "async")]
    batched: bool,
    /// Every field of a row and its type, e.g. `{id: UInt64, at:
    /// "DateTime64(3, 'UTC')"}`; the server reads the rows as these.
    input: Option<BTreeMap<String, String>>,
    /// Column → SQL on the fields of `input`, e.g. `search_hash:
    /// cityHash64(search)`; `null` keeps a field out of the table. Every
    /// other field is stored under its own name.
    expressions: Option<BTreeMap<String, Option<String>>>,
    /// Collect the rows of many executions into one request.
    batch: Option<BatchConfig>,
}

struct Insert {
    server: Arc<Server>,
    table: String,
    sql: String,
    rows: Template,
    dedup_token: Option<Template>,
    batched: bool,
    batcher: Option<Batcher>,
}

impl NodeType for InsertType {
    fn kind(&self) -> &'static str {
        "clickhouse_insert"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<InsertConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: InsertConfig = parse_config(config)?;
        let sql = insert_sql(
            &config.table,
            config.input.as_ref(),
            config.expressions.as_ref(),
        )?;
        let server = crate::server(cx, &config.datasource_ref)?;
        let batcher = config.batch.map(|batch| {
            let settings = base_settings(config.batched);
            Batcher::new(batch, server.clone(), sql.clone(), settings)
        });
        Ok(Box::new(Insert {
            server,
            table: config.table,
            sql,
            rows: cx.template(&config.rows)?,
            dedup_token: config
                .dedup_token
                .map(|token| cx.template(&token))
                .transpose()?,
            batched: config.batched,
            batcher,
        }))
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("rows", "integer")]
    }
}

/// `{rows: n}`, the number of rows sent; none sent for an empty list.
#[async_trait]
impl Node for Insert {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let (count, body) = lines(ev.template(&self.rows)?)?;
        if count == 0 {
            return Ok(json!({"rows": 0}));
        }
        let token = match &self.dedup_token {
            Some(token) => Some(token_text(ev.template(token)?)?),
            None => None,
        };
        let written = if let Some(batcher) = &self.batcher {
            batcher.insert(body, count, token, ev.deadline).await
        } else {
            let mut settings = base_settings(self.batched);
            settings.extend(token.map(|t| ("insert_deduplication_token", t)));
            (self.server)
                .insert(&self.sql, &body, &settings, ev.deadline)
                .await
        };
        written.map_err(|e| format!("insert into {}: {e}", self.table))?;
        Ok(json!({"rows": count}))
    }
}

/// Set on every insert, so the result does not depend on server defaults.
fn base_settings(batched: bool) -> Vec<(&'static str, String)> {
    let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
    vec![
        ("async_insert", flag(batched)),
        ("wait_for_async_insert", flag(true)),
        // ISO 8601 timestamps, as JSON events carry them.
        ("date_time_input_format", "best_effort".to_owned()),
        // A misspelt column fails instead of being dropped.
        ("input_format_skip_unknown_fields", flag(false)),
    ]
}

/// The rows as JSON lines, and how many there are.
fn lines(rows: Value) -> Result<(usize, Vec<u8>), String> {
    let rows = match rows {
        Value::Array(rows) => rows,
        row => vec![row],
    };
    let mut body = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if !row.is_object() {
            return Err(format!("rows: item {i} is not an object"));
        }
        serde_json::to_writer(&mut body, row).map_err(|e| e.to_string())?;
        body.push(b'\n');
    }
    Ok((rows.len(), body))
}

/// A missing token fails the node: inserting without one could duplicate.
fn token_text(token: Value) -> Result<String, String> {
    match token {
        Value::String(text) if !text.is_empty() => Ok(text),
        Value::Number(number) => Ok(number.to_string()),
        _ => Err("dedupToken must evaluate to a non-empty text or a number".into()),
    }
}
