//! `sql`: one statement per step on a datasource of type `postgres`. The
//! query names its parameters (`$account`); `params` gives their values from
//! pipeline values. The statement runs in a read-only transaction unless the
//! step says `write: true`; the server refuses a write otherwise.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::params;
use crate::server::{Query, Server};

pub struct SqlType;

/// Most rows a step returns.
const DEFAULT_LIMIT: usize = 1000;
/// Upper bound of `limit`, so that the row count fits the protocol.
const MAX_LIMIT: usize = 1_000_000;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SqlConfig {
    /// The datasource of type `postgres`.
    connection: String,
    /// SQL with named parameters, e.g. `WHERE account = $account`.
    query: String,
    /// Parameter name to value, e.g. `{account: "${event.account}"}`.
    params: Option<Value>,
    /// What the step puts out: `rows` (default), `one`, `first` or `value`.
    #[serde(default)]
    result: Shape,
    /// Most rows the step returns; more rows fail the step.
    #[serde(default = "default_limit")]
    limit: usize,
    /// Run the statement in a read-write transaction.
    #[serde(default)]
    write: bool,
    /// `number`: a true/false parameter is sent as 1/0 (for columns that
    /// hold flags as numbers); `boolean` (default): as true/false.
    #[serde(default)]
    booleans: Booleans,
    /// With `result: first` or `one`: a field of this name in the record
    /// with the number of rows the statement returned (0 for none, then the
    /// record has only it).
    count: Option<String>,
}

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

/// How a true/false parameter is sent.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Booleans {
    #[default]
    Boolean,
    Number,
}

/// What a step puts out.
#[derive(Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Shape {
    /// The list of rows, each an object of column to value.
    #[default]
    Rows,
    /// The single row; `null` when there is none.
    One,
    /// The first row (more rows are fine); `null` when there is none.
    First,
    /// The single column of the single row; `null` when there is no row.
    Value,
}

impl Shape {
    /// The type of the step's value, for the variable catalog.
    fn kind(self) -> &'static str {
        match self {
            Self::Rows => "list",
            Self::One | Self::First => "record",
            Self::Value => "any",
        }
    }
}

struct Step {
    server: Arc<Server>,
    /// The query with its parameters numbered.
    sql: String,
    names: Vec<String>,
    params: Option<Template>,
    shape: Shape,
    limit: usize,
    write: bool,
    count: Option<String>,
    booleans: Booleans,
    /// The query as written, shortened to one line, for errors.
    label: String,
}

impl NodeType for SqlType {
    fn kind(&self) -> &'static str {
        "sql"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<SqlConfig>()
    }

    // `simulatable` stays false: it sees no config, so a read cannot be told
    // apart from a step with `write: true`.

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: SqlConfig = parse_config(config)?;
        if !(1..=MAX_LIMIT).contains(&config.limit) {
            return Err(format!("limit: between 1 and {MAX_LIMIT}"));
        }
        if config.count.is_some() && !matches!(config.result, Shape::First | Shape::One) {
            return Err("count: with `result: first` or `one` (rows are a list to count)".into());
        }
        let bound = params::bind(&config.query)?;
        let params = config.params.as_ref().map(|p| cx.template(p)).transpose()?;
        if let Some(params) = &params {
            check_names(&bound.names, params)?;
        }
        Ok(Box::new(Step {
            server: crate::server(cx, &config.connection)?,
            sql: bound.sql,
            names: bound.names,
            params,
            shape: config.result,
            limit: config.limit,
            write: config.write,
            count: config.count,
            booleans: config.booleans,
            label: label(&config.query),
        }))
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let shape = match parse_config::<SqlConfig>(config) {
            Ok(config) => config.result,
            Err(_) => Shape::default(),
        };
        vec![Variable::new("", shape.kind())]
    }
}

/// Every `$name` of the query needs a value; checked at load when `params`
/// names its keys itself.
fn check_names(names: &[String], params: &Template) -> Result<(), String> {
    let Template::Object(entries) = params else {
        return Ok(());
    };
    for name in names {
        if !entries.iter().any(|(key, _)| key == name) {
            return Err(format!("params: no value for ${name}"));
        }
    }
    Ok(())
}

impl Step {
    /// The parameter values; true/false as 1/0 with `booleans: number`.
    fn params(&self, ev: &mut Eval<'_>) -> Result<Map<String, Value>, String> {
        let mut params = match &self.params {
            None => Map::new(),
            Some(template) => match ev.template(template)? {
                Value::Object(params) => params,
                _ => return Err("params must evaluate to an object".to_owned()),
            },
        };
        if self.booleans == Booleans::Number {
            for v in params.values_mut() {
                if let Value::Bool(b) = v {
                    *v = Value::from(u8::from(*b));
                }
            }
        }
        Ok(params)
    }
}

#[async_trait]
impl Node for Step {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let params = self.params(ev)?;
        let query = Query {
            sql: self.sql.clone(),
            names: self.names.clone(),
            params,
            limit: self.limit,
            write: self.write,
        };
        let rows = self
            .server
            .query(query, ev.deadline)
            .await
            .map_err(|e| format!("sql '{}': {e}", self.label))?;
        let n = rows.len();
        let value = shape(rows, self.shape)?;
        let Some(name) = &self.count else {
            return Ok(value);
        };
        let mut record = match value {
            Value::Object(record) => record,
            _ => Map::new(),
        };
        if record.contains_key(name) {
            return Err(format!(
                "sql '{}': count: '{name}' is also a column",
                self.label
            ));
        }
        record.insert(name.clone(), Value::from(n));
        Ok(Value::Object(record))
    }
}

/// `rows`: the list of rows; `one`: the single row; `first`: the first row;
/// `value`: its single column. Without a row, `one`, `first` and `value`
/// are `null`.
fn shape(rows: Vec<Value>, shape: Shape) -> Result<Value, String> {
    match shape {
        Shape::Rows => Ok(Value::Array(rows)),
        Shape::One => only(rows, "one").map(|row| row.unwrap_or(Value::Null)),
        Shape::First => Ok(rows.into_iter().next().unwrap_or(Value::Null)),
        Shape::Value => only(rows, "value")?.map_or(Ok(Value::Null), |row| single(&row)),
    }
}

/// The only row of a result that must have at most one.
fn only(rows: Vec<Value>, name: &str) -> Result<Option<Value>, String> {
    let mut rows = rows.into_iter();
    let first = rows.next();
    if rows.next().is_some() {
        let more = format!("result: {name} expects at most one row, the query returned more");
        return Err(more);
    }
    Ok(first)
}

/// The value of a row with one column.
fn single(row: &Value) -> Result<Value, String> {
    let mut columns = row.as_object().into_iter().flatten();
    let (_, value) = columns
        .next()
        .ok_or("result: value expects one column, the row has none")?;
    if columns.next().is_some() {
        return Err("result: value expects one column, the row has more".to_owned());
    }
    Ok(value.clone())
}

/// At most 60 characters of the query on one line.
fn label(sql: &str) -> String {
    let line = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(60) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}
