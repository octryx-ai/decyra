//! Block `fuzzy`: fuzzy rule bases evaluated natively — linguistic input
//! variables with membership functions, rules with AND / OR / NOT, one or
//! more chained rule bases, and defuzzification to one number per output
//! variable (`docs/concepts/fuzzy.md`).
//!
//! The model (a literal or a table reference) is compiled once per content
//! into a flat plan and shared; an evaluation reads the declared fields
//! from the `from` records (as Python's `float()`, missing as NaN), and
//! the value is a record with one number per output variable (for a
//! `degrees` output a record of its term degrees), plus `fired` (the
//! strongest rules with their degree) when asked for.

use std::sync::Arc;

pub use decyra_models::fuzzy::Plan;
use decyra_models::fuzzy::{Layout, inputs};

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Ports, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Pick, contract};
use crate::read::{self, Names};
use crate::tables::Fallible;

/// The most rules `fired` lists.
const MAX_FIRED: usize = 100;

pub(crate) struct FuzzyType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FuzzyConfig {
    #[serde(flatten)]
    common: Common,
    /// The record (or list of records) the input fields are read from.
    from: Value,
    /// The fuzzy model: an object or a table reference (`file#/pointer`).
    model: Value,
    /// List the strongest fired rules (0: none).
    #[serde(default)]
    fired: usize,
}

/// A variant's plan with the names it reads.
struct Compiled {
    plan: Plan,
    names: Names,
}

struct FuzzyNode {
    pick: Pick,
    from: Template,
    compiled: Vec<Arc<Compiled>>,
    layouts: Vec<Layout>,
    fired: usize,
}

impl NodeType for FuzzyType {
    fn kind(&self) -> &'static str {
        "fuzzy"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FuzzyConfig>()
    }

    fn contract(&self) -> Contract {
        contract(
            "fuzzy",
            "Fuzzy rule bases: membership functions, rules with AND/OR, chained bases, defuzzification",
        )
        .input("from", ValueType::Any)
        .param("model", Param::new(ValueType::Any))
        .param("fired", Param::new(ValueType::Number).default(0.into()))
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: FuzzyConfig = parse_config(config)?;
        if c.fired > MAX_FIRED {
            return Err(format!("fuzzy: `fired` is at most {MAX_FIRED}"));
        }
        let tables = c.common.tables(cx)?;
        let compiled = tables.each("fuzzy", &c.model, |model| {
            let plan = Plan::parse(model)?;
            let fields: Vec<Option<String>> = plan.fields().iter().cloned().map(Some).collect();
            Ok(Compiled {
                names: Names::new(&fields),
                plan,
            })
        })?;
        drop(tables);
        let layouts = (compiled.iter())
            .map(|v| Layout::new(&v.plan, c.fired > 0))
            .collect();
        Ok(Box::new(FuzzyNode {
            pick: c.common.pick(cx)?,
            from: cx.template(&c.from)?,
            layouts,
            compiled,
            fired: c.fired,
        }))
    }

    /// The fields the inputs read below `from` and the output variables.
    fn ports(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Option<Ports>, String> {
        let c: FuzzyConfig = parse_config(config)?;
        let Some(prefix) = Ports::input_path(&c.from) else {
            return Ok(None);
        };
        let tables = c.common.tables(cx)?;
        let all = tables.each("fuzzy ports", &c.model, |model| {
            decyra_models::ports::fuzzy(model, &prefix, c.fired > 0)
        })?;
        Ok(Some(crate::ports::union(&all)))
    }
}

#[async_trait]
impl Node for FuzzyNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("fuzzy: {e}")))
    }
}

impl FuzzyNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let i = self.pick.index(ev)?;
        let compiled = &self.compiled[i];
        let records = read::records(&ev.value(&self.from)?);
        let values = inputs(&compiled.plan, &compiled.names, &records)?;
        let mut out = vec![f64::NAN; compiled.plan.width()];
        let layout = &self.layouts[i];
        if self.fired == 0 {
            compiled.plan.evaluate(&values, &mut out);
            return Ok(layout.record.of(layout.values(&out).into_iter()));
        }
        let fired = compiled.plan.evaluate_fired(&values, &mut out, self.fired);
        let fired: rhai::Array = (fired.into_iter())
            .map(|(rule, degree)| {
                let mut map = rhai::Map::new();
                map.insert("rule".into(), rule.into());
                map.insert("degree".into(), Dynamic::from_float(degree));
                Dynamic::from_map(map)
            })
            .collect();
        let values = layout.values(&out).into_iter();
        Ok(layout.record.of(values.chain([Dynamic::from_array(fired)])))
    }
}
