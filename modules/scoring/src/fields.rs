//! Block `fields`: many fields of records read by path and normalized in
//! one native step — what scripts otherwise do one value at a time.
//!
//! Input `from` is a record or a list of records, searched in order: for
//! each path of a field (its `path`, a dot path or a list of them, then
//! the alternative paths the alias table has for the field's name) the
//! first record that has it wins. A path that leads to `()`, a record or a
//! list is not had. Each field's `steps` then run in order, and the value
//! is converted to the field's `type` (`text` by default). The value is a
//! record of all field names (with `prefix`), absent ones `()`.
//!
//! Unknown transforms and arguments of the wrong type are load-time
//! errors; tables (`aliases`, `fields`, `replace` maps) are read once per
//! revision and shared (`tables.rs`).

pub(crate) mod plan;
pub(crate) mod steps;
mod text;
mod transforms;

use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait, parse_config};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Record, contract, table_param};
use crate::read;
use crate::tables::Fallible;

pub(crate) struct FieldsType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FieldsConfig {
    #[serde(flatten)]
    common: Common,
    /// The records to read from, in order.
    from: Value,
    /// Field name → alternative paths: a map or a table reference.
    #[serde(default)]
    aliases: Option<Value>,
    /// The field entries: a list or a table reference.
    fields: Value,
    /// Before every field name of the record.
    #[serde(default)]
    prefix: String,
}

struct FieldsNode {
    from: Template,
    /// The declared entries (shared with every step naming the same bytes).
    entries: Arc<plan::Entries>,
    /// Per field: the alternative paths of the alias table.
    alias_paths: Vec<Vec<plan::Path>>,
    record: Record,
}

impl NodeType for FieldsType {
    fn kind(&self) -> &'static str {
        "fields"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FieldsConfig>()
    }

    fn contract(&self) -> Contract {
        contract(
            "fields",
            "Many fields from records by path, normalized in one step (trim, case, cut, defaults, joins, hashes, numbers, dates)",
        )
        .input("from", ValueType::Any)
        .param("aliases", table_param(ValueType::Any))
        .param("fields", Param::new(ValueType::Any))
        .param("prefix", Param::new(ValueType::Text).default("".into()))
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: FieldsConfig = parse_config(config)?;
        if c.common.variants.len() > 1 {
            return Err("fields: takes no variants".into());
        }
        let tables = c.common.tables(cx)?;
        let entries = tables
            .each("fields", &c.fields, |v| plan::entries(v, &tables))?
            .swap_remove(0);
        let aliases = tables.of(0, "fields-aliases", c.aliases.as_ref(), plan::aliases)?;
        let alias_paths = (entries.iter())
            .map(|entry| {
                aliases
                    .as_ref()
                    .and_then(|all| all.get(&entry.name))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        drop(tables);
        let names: Vec<String> = (entries.iter())
            .map(|entry| format!("{}{}", c.prefix, entry.name))
            .collect();
        Ok(Box::new(FieldsNode {
            from: cx.template(&c.from)?,
            record: Record::new(names.iter().map(String::as_str)),
            entries,
            alias_paths,
        }))
    }
}

#[async_trait]
impl Node for FieldsNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("fields: {e}")))
    }
}

impl FieldsNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let records = read::records(&ev.value(&self.from)?);
        let values: Vec<Dynamic> = (self.entries.iter().zip(&self.alias_paths))
            .map(|(entry, alias_paths)| field(entry, alias_paths, &records))
            .collect::<Fallible<_>>()?;
        Ok(self.record.of_some(values.into_iter().map(Some)))
    }
}

/// One field: read, transform, convert; `()` when it is absent.
fn field(
    entry: &plan::Entry,
    alias_paths: &[plan::Path],
    records: &[Dynamic],
) -> Fallible<Dynamic> {
    let found = steps::find(&entry.paths, records).or_else(|| steps::find(alias_paths, records));
    let value = steps::apply(&entry.steps, found, records)
        .and_then(|value| steps::convert(entry.kind, value))
        .map_err(|e| format!("field '{}': {e}", entry.name))?;
    Ok(value.map_or(Dynamic::UNIT, |value| value.dynamic()))
}
