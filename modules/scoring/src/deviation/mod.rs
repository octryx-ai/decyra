//! Block `deviation`: how far values lie from their reference distribution,
//! value by value, with summaries. Methods:
//! - `knots`: surprise `-ln p` against knot tables (an ECDF as knots);
//! - `tail`: tail surprise against grid tables, the table per value fixed
//!   or chosen by the event's `context`;
//! - `standard`: `(x - center) / scale` with missing values at the center,
//!   optionally followed by missing flags (an isolation forest's row);
//! - `robust`: clipped robust scores, optionally the reconstruction error
//!   against principal components (also per `context`).
//!
//! The value is `{values, mean[, top][, error, contextError]}`; with
//! `float32` the inputs, values and summaries are float32 as numpy's
//! float32 arrays compute them.

mod methods;

use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait, parse_config};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Pick, Record, contract, table_param};
use crate::kern::{f32r, partition, sum, sum_f32, top_mean_f32};
use crate::read::{self, Names};
use crate::tables::Fallible;
use methods::{Extra, Method};

pub(crate) struct DeviationType;

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Knots,
    Tail,
    Standard,
    Robust,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct DeviationConfig {
    #[serde(flatten)]
    common: Common,
    /// A list of numbers, or a record read by `columns`.
    values: Value,
    /// The event's context (a text), for `select` and `componentsBy`.
    #[serde(default)]
    context: Option<Value>,
    /// `knots` (surprise against knot tables), `tail` (tail surprise against grid tables),
    /// `standard` (`(x - center) / scale`) or `robust` (clipped robust scores, optionally with the
    /// reconstruction error).
    method: Kind,
    /// Names to read from a record, in order.
    #[serde(default)]
    columns: Option<Value>,
    /// Inputs, values and summaries in float32, as numpy's float32 arrays compute them.
    #[serde(default)]
    float32: bool,
    /// Knot or tail tables.
    #[serde(default)]
    tables: Option<Value>,
    /// `knots`: the value positions that have a table, in table order.
    #[serde(default)]
    positions: Option<Value>,
    /// `knots`: the surprise of ±inf per table.
    #[serde(default)]
    beyond: Option<Value>,
    /// `tail`: the table of each value, or a map from context to that list.
    #[serde(default)]
    select: Option<Value>,
    /// `standard` and `robust`: the center per value (a list or a table reference).
    #[serde(default)]
    center: Option<Value>,
    /// `standard` and `robust`: the scale per value (a list or a table reference).
    #[serde(default)]
    scale: Option<Value>,
    /// `standard`: append a missing flag per value.
    #[serde(default)]
    flags: bool,
    /// `robust`: which values are taken as `log1p(max(x, 0))` (booleans).
    #[serde(default)]
    log1p: Option<Value>,
    /// `robust`: scores are clipped to ±limit.
    #[serde(default)]
    limit: Option<f64>,
    /// `robust`: principal components (rows of numbers); the reconstruction error against them is
    /// added as `error`.
    #[serde(default)]
    components: Option<Value>,
    /// `robust`: components per `context` (a map from context to rows); the error is added as
    /// `contextError`.
    #[serde(default)]
    components_by: Option<Value>,
    /// The mean of the `top` largest values as a summary.
    #[serde(default)]
    top: Option<Value>,
}

struct Model {
    names: Option<Names>,
    method: Method,
    top: Option<usize>,
}

struct DeviationNode {
    pick: Pick,
    values: Template,
    context: Option<Template>,
    models: Vec<Arc<Model>>,
    float32: bool,
    record: Record,
}

impl NodeType for DeviationType {
    fn kind(&self) -> &'static str {
        "deviation"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<DeviationConfig>()
    }

    fn contract(&self) -> Contract {
        let mut c = contract("deviation", "How far values lie from their reference distribution (knots, tails, standard and robust scores)")
            .input("values", ValueType::Any)
            .input("context", ValueType::Text)
            .param("method", Param::new(ValueType::Text))
            .param("float32", Param::new(ValueType::Bool).default(false.into()))
            .param("flags", Param::new(ValueType::Bool).default(false.into()))
            .param("limit", Param::new(ValueType::Number).optional());
        for name in [
            "columns",
            "tables",
            "positions",
            "beyond",
            "select",
            "center",
            "scale",
            "log1p",
            "components",
            "componentsBy",
            "top",
        ] {
            c = c.param(name, table_param(ValueType::Any));
        }
        if let Some(port) = c.inputs.get_mut("context") {
            port.optional = true;
        }
        c.open_outputs = false;
        c.output("values", ValueType::Vector)
            .output("mean", ValueType::Number)
            .output("top", ValueType::Number)
            .output("error", ValueType::Number)
            .output("contextError", ValueType::Number)
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: DeviationConfig = parse_config(config)?;
        let tables = c.common.tables(cx)?;
        let models = (0..tables.variants.len())
            .map(|i| build::model(&c, &tables, i))
            .collect::<Fallible<Vec<_>>>()?;
        drop(tables);
        let mut outputs = vec!["values", "mean"];
        if c.top.is_some() {
            outputs.push("top");
        }
        if c.components.is_some() {
            outputs.extend(["error", "contextError"]);
        }
        Ok(Box::new(DeviationNode {
            pick: c.common.pick(cx)?,
            values: cx.template(&c.values)?,
            context: c.context.as_ref().map(|v| cx.template(v)).transpose()?,
            models,
            float32: c.float32,
            record: Record::new(outputs.into_iter()),
        }))
    }
}

mod build;

#[async_trait]
impl Node for DeviationNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("deviation: {e}")))
    }
}

impl DeviationNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let model = &self.models[self.pick.index(ev)?];
        let input = ev.value(&self.values)?;
        let mut x = match &model.names {
            Some(names) => names.floats(&read::records(&input))?,
            None => read::floats(&input)?,
        };
        if self.float32 {
            for v in &mut x {
                *v = f32r(*v);
            }
        }
        if model.method.width().is_some_and(|w| w != x.len()) {
            return Err(format!(
                "{} values, the tables have {}",
                x.len(),
                model.method.width().unwrap_or_default()
            ));
        }
        let context = match &self.context {
            Some(t) => read::text(&ev.value(t)?).map(|s| s.to_string()),
            None => None,
        };
        let (values, extra) = model.method.run(&x, context.as_deref(), self.float32)?;
        Ok(self.output(model, values, &extra))
    }

    #[allow(clippy::cast_precision_loss)]
    fn output(&self, model: &Model, values: Vec<f64>, extra: &Extra) -> Dynamic {
        let n = values.len() as f64;
        let mean = if self.float32 {
            f32r(sum_f32(&values) / n)
        } else {
            sum(&values) / n
        };
        let top = model.top.map(|k| {
            if self.float32 {
                top_mean_f32(&values, k)
            } else {
                top_mean(&values, k)
            }
        });
        let numbers = [Some(mean), top, extra.error, extra.context_error]
            .into_iter()
            .flatten();
        let fields = std::iter::once(decyra_sdk::Table::of_floats(values))
            .chain(numbers.map(Dynamic::from_float));
        self.record.of(fields)
    }
}

/// The mean of the `k` largest values (numpy's partition, float64 sum).
#[allow(clippy::cast_precision_loss)]
fn top_mean(s: &[f64], k: usize) -> f64 {
    if s.len() <= k || k == 0 {
        return sum(s) / s.len() as f64;
    }
    let mut negated: Vec<f64> = s.iter().map(|v| v * -1.0).collect();
    partition(&mut negated, k - 1);
    let first: Vec<f64> = negated[..k].iter().map(|v| v * -1.0).collect();
    sum(&first) / k as f64
}
