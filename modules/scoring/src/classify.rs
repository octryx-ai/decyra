//! Block `classify`: category tables from the bundle map an input value
//! to a target — exact values, wildcards (`*`, `?`), inclusive numeric
//! ranges — with a chosen precedence and a default
//! (`docs/concepts/classify.md`).
//!
//! Each table (a literal or a table reference) is compiled once per
//! content: exact values into hash maps, ranges into disjoint sorted
//! pieces (one binary search), wildcards into an ordered list of plain
//! prefix / suffix / substring tests or a small matcher. One step holds
//! several classifiers; its value is a record with one value each.

use std::sync::Arc;

pub use decyra_models::classify::Classifiers;
use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Ports, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Pick, contract};
use crate::read;
use crate::tables::Fallible;

pub(crate) struct ClassifyType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClassifyConfig {
    #[serde(flatten)]
    common: Common,
    /// The record (or list of records) the input fields are read from.
    from: Value,
    /// The classifiers: an object or a table reference (`file#/pointer`).
    model: Value,
}

struct ClassifyNode {
    pick: Pick,
    from: Template,
    compiled: Vec<Arc<Classifiers>>,
}

impl NodeType for ClassifyType {
    fn kind(&self) -> &'static str {
        "classify"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ClassifyConfig>()
    }

    fn contract(&self) -> Contract {
        contract(
            "classify",
            "Category tables: exact values, wildcards and numeric ranges to a name, index or number",
        )
        .input("from", ValueType::Any)
        .param("model", Param::new(ValueType::Any))
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: ClassifyConfig = parse_config(config)?;
        let tables = c.common.tables(cx)?;
        let compiled = tables.each("classify", &c.model, Classifiers::parse)?;
        drop(tables);
        Ok(Box::new(ClassifyNode {
            pick: c.common.pick(cx)?,
            from: cx.template(&c.from)?,
            compiled,
        }))
    }

    /// The fields the classifiers read below `from` and their names.
    fn ports(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Option<Ports>, String> {
        let c: ClassifyConfig = parse_config(config)?;
        let Some(prefix) = Ports::input_path(&c.from) else {
            return Ok(None);
        };
        let tables = c.common.tables(cx)?;
        let all = tables.each("classify ports", &c.model, |model| {
            decyra_models::ports::classify(model, &prefix)
        })?;
        Ok(Some(crate::ports::union(&all)))
    }
}

#[async_trait]
impl Node for ClassifyNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("classify: {e}")))
    }
}

impl ClassifyNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let i = self.pick.index(ev)?;
        let records = read::records(&ev.value(&self.from)?);
        self.compiled[i].record_of(&records)
    }
}
