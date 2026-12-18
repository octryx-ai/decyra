//! Block `matrix_filter`: conditions over the rows of a list (a history,
//! a matrix of earlier events) and aggregates of the rows that pass —
//! count, distinct, min, max, last, sums, mean, standard deviation,
//! z-score, joined text, the rows or their numbers
//! (`docs/concepts/classify.md`, «Matrix-Filter»).
//!
//! The model (a literal or a table reference) is compiled once per
//! content; an evaluation reads the used cells of every row once and runs
//! the filters in order (a later filter may read an earlier one's output,
//! or scan only the rows it selected).
//! The value is a record with one entry per output that is written.

use std::sync::Arc;

pub use decyra_models::matrix_filter::Plan;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Ports, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::catalogues::Catalogues;
use crate::common::{Common, Pick, Record, contract};
use crate::read::{self, Names};
use crate::tables::Fallible;

pub(crate) struct MatrixFilterType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MatrixFilterConfig {
    #[serde(flatten)]
    common: Common,
    /// The rows: a list of records, or of lists (with `columns`); with
    /// named `lists` in the model, a record of such lists.
    rows: Value,
    /// The record (or list of records) the model's fields are read from.
    #[serde(default)]
    from: Option<Value>,
    /// The filters: an object or a table reference (`file#/pointer`).
    model: Value,
    /// Written by the compiler: the type catalogues of the formula set that binds the block (a model
    /// without `types` takes them).
    #[serde(default)]
    type_catalogs: Vec<String>,
}

struct Compiled {
    plan: Plan,
    names: Names,
    record: Record,
}

struct MatrixFilterNode {
    pick: Pick,
    rows: Template,
    from: Option<Template>,
    compiled: Vec<Arc<Compiled>>,
}

impl NodeType for MatrixFilterType {
    fn kind(&self) -> &'static str {
        "matrix_filter"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<MatrixFilterConfig>()
    }

    fn contract(&self) -> Contract {
        let mut c = contract(
            "matrix_filter",
            "Conditions over the rows of a list and aggregates of the rows that pass",
        )
        .input("rows", ValueType::Any)
        .input("from", ValueType::Any)
        .param("model", Param::new(ValueType::Any));
        if let Some(port) = c.inputs.get_mut("from") {
            port.optional = true;
        }
        c
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: MatrixFilterConfig = parse_config(config)?;
        let tables = c.common.tables(cx)?;
        let catalogues = Catalogues::of(&tables, "matrix_filter", &c.model, &c.type_catalogs, cx)?;
        let kind = format!("matrix_filter {}", catalogues.key);
        let compiled = tables.each(&kind, &c.model, |model| {
            let plan = Plan::parse(&catalogues.apply(model))?;
            Ok(Compiled {
                names: Names::new(&plan.fields()),
                record: Record::new(plan.names().iter().map(String::as_str)),
                plan,
            })
        })?;
        drop(tables);
        if c.from.is_none() && compiled.iter().any(|v| v.plan.reads_from()) {
            return Err("matrix_filter: the model reads fields, so the step needs `from`".into());
        }
        Ok(Box::new(MatrixFilterNode {
            pick: c.common.pick(cx)?,
            rows: cx.template(&c.rows)?,
            from: c.from.as_ref().map(|f| cx.template(f)).transpose()?,
            compiled,
        }))
    }

    /// The lists below `rows` (the one list: `rows` itself), the fields
    /// the filters read below `from`, and the outputs.
    fn ports(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Option<Ports>, String> {
        let c: MatrixFilterConfig = parse_config(config)?;
        let from = c.from.as_ref().map(Ports::input_path);
        let (Some(rows), Some(from)) =
            (Ports::input_path(&c.rows), from.unwrap_or(Some(Vec::new())))
        else {
            return Ok(None);
        };
        let tables = c.common.tables(cx)?;
        let catalogues = Catalogues::of(&tables, "matrix_filter", &c.model, &c.type_catalogs, cx)?;
        let kind = format!("matrix_filter ports {}", catalogues.key);
        let all = tables.each(&kind, &c.model, |model| {
            decyra_models::ports::matrix_filter(&catalogues.apply(model), &rows, &from)
        })?;
        Ok(Some(crate::ports::union(&all)))
    }
}

#[async_trait]
impl Node for MatrixFilterNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("matrix_filter: {e}")))
    }
}

impl MatrixFilterNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let compiled = &self.compiled[self.pick.index(ev)?];
        let vars = match &self.from {
            Some(from) => compiled.names.values(&read::records(&ev.value(from)?))?,
            None => vec![None; compiled.names.len()],
        };
        let rows = ev.value(&self.rows)?;
        let values = compiled.plan.evaluate(&rows, vars)?;
        Ok(compiled.record.of_some(values.into_iter()))
    }
}
