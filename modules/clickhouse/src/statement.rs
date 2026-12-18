//! `clickhouse_query` (read-only; the rows as JSON objects) and
//! `clickhouse_exec` (jobs such as `INSERT … SELECT` or `OPTIMIZE`).
//! The SQL names values as `{name:Type}`; `params` gives them, and the
//! server parses each by its type, so a value never becomes SQL.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::server::Server;

pub struct QueryType;
pub struct ExecType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StatementConfig {
    /// The store of type `clickhouse` the statement runs on.
    datasource_ref: String,
    /// SQL with parameters, e.g. `WHERE id = {id:UInt64}`.
    sql: Option<String>,
    /// Instead of `sql`: a bundle file holding it, e.g. `sql/hubs.sql`.
    sql_file: Option<String>,
    /// An object: parameter name to value.
    params: Option<Value>,
    /// `clickhouse_query` only: 64-bit (and wider) integers as text, e.g.
    /// `"18446744073709551615"`, as clients that read JSON safely get them.
    #[serde(default)]
    int64_as_text: bool,
}

struct Statement {
    server: Arc<Server>,
    sql: String,
    params: Option<Template>,
    int64_as_text: bool,
    /// The SQL shortened to one line, for errors.
    label: String,
}

struct Query(Statement);
struct Exec(Statement);

impl Statement {
    fn compile(config: &Config, cx: &mut CompileCx<'_>) -> Result<Self, String> {
        let config: StatementConfig = parse_config(config)?;
        let sql = match (config.sql, &config.sql_file) {
            (Some(sql), None) => sql,
            (None, Some(file)) => cx.file(file)?.to_owned(),
            _ => return Err("give either sql or sqlFile".into()),
        };
        Ok(Self {
            server: crate::server(cx, &config.datasource_ref)?,
            params: config.params.as_ref().map(|p| cx.template(p)).transpose()?,
            int64_as_text: config.int64_as_text,
            label: label(&sql),
            sql,
        })
    }

    fn params(&self, ev: &mut Eval<'_>) -> Result<Map<String, Value>, String> {
        let Some(params) = &self.params else {
            return Ok(Map::new());
        };
        match ev.template(params)? {
            Value::Object(params) => Ok(params),
            _ => Err("params must evaluate to an object".into()),
        }
    }
}

impl NodeType for QueryType {
    fn kind(&self) -> &'static str {
        "clickhouse_query"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<StatementConfig>()
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let statement = Statement::compile(config, cx)?;
        check_read_only(&statement.sql)?;
        Ok(Box::new(Query(statement)))
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("", "list")]
    }
}

impl NodeType for ExecType {
    fn kind(&self) -> &'static str {
        "clickhouse_exec"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<StatementConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let statement = Statement::compile(config, cx)?;
        if statement.int64_as_text {
            return Err("int64AsText: only clickhouse_query returns rows".into());
        }
        Ok(Box::new(Exec(statement)))
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("done", "boolean")]
    }
}

/// The rows, each an object of column to value.
#[async_trait]
impl Node for Query {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let statement = &self.0;
        let params = statement.params(ev)?;
        let rows = statement.server.query(
            &statement.sql,
            &params,
            statement.int64_as_text,
            ev.deadline,
        );
        rows.await
            .map(Value::Array)
            .map_err(|e| format!("query '{}': {e}", statement.label))
    }
}

/// `{done: true}` once the server finished the statement.
#[async_trait]
impl Node for Exec {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let params = self.0.params(ev)?;
        self.0
            .server
            .exec(&self.0.sql, &params, ev.deadline)
            .await
            .map_err(|e| format!("exec '{}': {e}", self.0.label))?;
        Ok(json!({"done": true}))
    }
}

/// A simple check at load time, not a sandbox: the first word after any
/// comments must be `SELECT` or `WITH`. Only a user with `readonly` set
/// makes the server itself refuse writes.
fn check_read_only(sql: &str) -> Result<(), String> {
    let first = without_comments(sql)
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();
    if first.eq_ignore_ascii_case("SELECT") || first.eq_ignore_ascii_case("WITH") {
        Ok(())
    } else {
        Err("sql: clickhouse_query runs SELECT or WITH only; use clickhouse_exec".into())
    }
}

/// The SQL after leading `-- …` and `/* … */` comments and white space.
fn without_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map_or("", |(_, after)| after);
        } else {
            return sql;
        }
    }
}

/// At most 60 characters of the SQL on one line.
fn label(sql: &str) -> String {
    let line = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(60) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}
