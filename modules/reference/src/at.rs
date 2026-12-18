//! Node `reference_at`: the value of a key at a point in time in a time
//! index of the current generation (`time.rs`). Missing — no row of the key
//! valid then, an unknown key, a key or time that is none — gives `default`
//! or `null`. It runs without waiting, so scripts call it as a script
//! block (`run_block`).

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Table, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::data::ReferenceSource;
use crate::moment::{Unit, millis};
use crate::nodes::source;
use crate::time::key_text;

pub(crate) struct AtType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AtConfig {
    /// The `reference` store whose address index is read.
    source: String,
    /// A time index of the datasource (`timeIndexes`).
    index: String,
    /// The key (a template), e.g. `${event.currency}`.
    key: Value,
    /// The point in time (a template): a number in `unit` since the Unix
    /// epoch, or ISO 8601 text.
    at: Value,
    /// The unit of a number in `at`: `millis` (default) or `seconds`.
    #[serde(default)]
    unit: Unit,
    /// The value (a template) when nothing is found or no generation is
    /// loaded yet.
    default: Option<Value>,
}

struct ReferenceAt {
    source: Arc<dyn ReferenceSource>,
    index: String,
    key: Template,
    at: Template,
    unit: Unit,
    default: Option<Template>,
}

impl NodeType for AtType {
    fn kind(&self) -> &'static str {
        "reference_at"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<AtConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: AtConfig = parse_config(config)?;
        let source = source(cx, &config.source)?;
        if !source.time_indexes().contains(&config.index) {
            return Err(format!(
                "datasource '{}' has no time index '{}'",
                config.source, config.index
            ));
        }
        Ok(Box::new(ReferenceAt {
            source,
            index: config.index,
            key: cx.template(&config.key)?,
            at: cx.template(&config.at)?,
            unit: config.unit,
            default: config.default.map(|d| cx.template(&d)).transpose()?,
        }))
    }
}

#[async_trait]
impl Node for ReferenceAt {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        self.value(ev)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map(|value| Table::of(&value)))
    }
}

impl ReferenceAt {
    fn value(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let found = match (self.source.current(), &self.default) {
            (Ok(reference), _) => {
                let index = reference.time(&self.index).ok_or_else(|| {
                    format!(
                        "reference_at needs a json generation with time index '{}'",
                        self.index
                    )
                })?;
                let key = key_text(&ev.template(&self.key)?);
                let ms = millis(&ev.template(&self.at)?, self.unit);
                let found = key.zip(ms).and_then(|(key, ms)| index.get(&key, ms));
                found.cloned().unwrap_or(Value::Null)
            }
            (Err(_), Some(_)) => Value::Null,
            (Err(error), None) => return Err(error),
        };
        match &self.default {
            Some(default) if found.is_null() => ev.template(default),
            _ => Ok(found),
        }
    }
}
