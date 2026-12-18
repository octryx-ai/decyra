//! Block `json_text`: values of a record as one JSON object text, as
//! Python's `json.dumps` writes it: the keys in exactly the order `keys`
//! gives, `", "` between items and `": "` after a key, floats as `repr`,
//! integers as integers, `true` / `false` / `null`, and text escaped as
//! `ensureAscii` says. A key the record does not have is `null`, or with
//! `missing: skip` left out. The value is `{text}`.

use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait, parse_config};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Record, contract};
use crate::json;
use crate::read::{self, Names};
use crate::tables::Fallible;

pub(crate) struct JsonTextType;

/// What a key the record does not have becomes.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Missing {
    #[default]
    Null,
    Skip,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct JsonTextConfig {
    #[serde(flatten)]
    common: Common,
    /// The record to read from.
    from: Value,
    /// The keys in order: a list or a table reference.
    keys: Value,
    /// Escape text outside ' '..'~' as `\uXXXX` (Python's `ensure_ascii`).
    #[serde(default = "yes")]
    ensure_ascii: bool,
    /// A key the record lacks: `null` (the default) or `skip` (left out).
    #[serde(default)]
    missing: Missing,
}

fn yes() -> bool {
    true
}

struct JsonTextNode {
    from: Template,
    keys: Arc<Vec<String>>,
    names: Names,
    record: Record,
    ensure_ascii: bool,
    missing: Missing,
}

impl NodeType for JsonTextType {
    fn kind(&self) -> &'static str {
        "json_text"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<JsonTextConfig>()
    }

    fn contract(&self) -> Contract {
        let mut c = contract(
            "json_text",
            "A record's values as one JSON object text, as Python's json.dumps writes it",
        )
        .input("from", ValueType::Record)
        .param("keys", Param::new(ValueType::Any))
        .param(
            "ensureAscii",
            Param::new(ValueType::Bool).default(true.into()),
        )
        .param(
            "missing",
            Param::new(ValueType::Text).default("null".into()),
        )
        .output("text", ValueType::Text);
        c.open_outputs = false;
        c
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: JsonTextConfig = parse_config(config)?;
        if c.common.variants.len() > 1 {
            return Err("json_text: takes no variants".into());
        }
        let tables = c.common.tables(cx)?;
        let keys = tables
            .each("json_text-keys", &c.keys, json::texts)?
            .swap_remove(0);
        drop(tables);
        let names: Vec<Option<String>> = keys.iter().map(|k| Some(k.clone())).collect();
        Ok(Box::new(JsonTextNode {
            from: cx.template(&c.from)?,
            names: Names::new(&names),
            keys,
            record: Record::new(["text"].into_iter()),
            ensure_ascii: c.ensure_ascii,
            missing: c.missing,
        }))
    }
}

#[async_trait]
impl Node for JsonTextNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("json_text: {e}")))
    }
}

impl JsonTextNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let records = read::records(&ev.value(&self.from)?);
        let values = self.names.values(&records)?;
        let mut out = String::from("{");
        let mut first = true;
        for (key, value) in self.keys.iter().zip(&values) {
            let value = match value {
                Some(v) => v,
                None if self.missing == Missing::Skip => continue,
                None => &Dynamic::UNIT,
            };
            if !first {
                out.push_str(", ");
            }
            first = false;
            out.push_str(&decyra_sdk::py_json_text(key, self.ensure_ascii));
            out.push_str(": ");
            out.push_str(&decyra_sdk::py_json_value(value, self.ensure_ascii)?);
        }
        out.push('}');
        Ok(self.record.of(std::iter::once(Dynamic::from(out))))
    }
}
