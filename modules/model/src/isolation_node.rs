//! Node `isolation_forest`: the anomaly score of one row.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::isolation::Forest;

pub(crate) struct ForestType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ForestConfig {
    /// Bundle file written by `tools/export_isolation_forest.py`.
    model: String,
    /// The row in the model's column order (a list of numbers).
    inputs: Value,
}

struct ForestNode {
    forest: Arc<Forest>,
    inputs: Template,
}

impl NodeType for ForestType {
    fn kind(&self) -> &'static str {
        "isolation_forest"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ForestConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        crate::outputs::isolation_forest()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ForestConfig = parse_config(config)?;
        let document: Value = decyra_sdk::data_file::parse(&config.model, cx.file(&config.model)?)
            .map_err(|e| format!("model '{}': {e}", config.model))?;
        let forest =
            Forest::parse(&document).map_err(|e| format!("model '{}': {e}", config.model))?;
        Ok(Box::new(ForestNode {
            forest: Arc::new(forest),
            inputs: cx.template(&config.inputs)?,
        }))
    }
}

/// Output: `{score}`, sklearn's `-score_samples` (higher = more unusual).
#[async_trait]
impl Node for ForestNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let inputs = ev.template(&self.inputs)?;
        let row: Vec<f64> = inputs
            .as_array()
            .ok_or("inputs must be a list")?
            .iter()
            .map(|v| v.as_f64().unwrap_or(f64::NAN))
            .collect();
        Ok(json!({"score": self.forest.score(&row)?}))
    }
}
