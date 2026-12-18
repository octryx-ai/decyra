//! Block `vector`: named numbers from records in a declared order, e.g. a
//! feature row or a model's inputs. Each name is read as Python's
//! `float()` reads a value (missing and `()` NaN, text parsed, booleans
//! 1 / 0); a later record wins a name. Optionally rounded to float32 (all,
//! or all but the `float64` names). The value is a record of the names
//! (or of `keys`), or with `output: list` a list in the declared order.

use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Table, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Pick, Record, contract, table_param};
use crate::json;
use crate::kern::f32r;
use crate::read::{self, Names};
use crate::tables::Fallible;

pub(crate) struct VectorType;

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Output {
    #[default]
    Record,
    List,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct VectorConfig {
    #[serde(flatten)]
    common: Common,
    /// The record (or list of records) to read from.
    from: Value,
    /// The names in order: a list or a table reference.
    columns: Value,
    /// Output names for the columns, in the same order (default: the
    /// columns); a later equal key wins.
    #[serde(default)]
    keys: Option<Value>,
    /// Round to float32.
    #[serde(default)]
    float32: bool,
    /// Names kept float64 when `float32` is set.
    #[serde(default)]
    float64: Option<Value>,
    /// `record` (the default) or `list` (in the declared order).
    #[serde(default)]
    output: Output,
}

/// One variant's layout: the names, which stay float64, the output record.
struct Layout {
    names: Names,
    keep: Vec<bool>,
    record: Record,
}

struct VectorNode {
    pick: Pick,
    from: Template,
    layouts: Vec<Arc<Layout>>,
    float32: bool,
    output: Output,
}

impl NodeType for VectorType {
    fn kind(&self) -> &'static str {
        "vector"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<VectorConfig>()
    }

    fn contract(&self) -> Contract {
        contract(
            "vector",
            "Named numbers from records in a declared order (a feature row, model inputs)",
        )
        .input("from", ValueType::Any)
        .param("columns", table_param(ValueType::Any))
        .param("keys", table_param(ValueType::Any))
        .param("float32", Param::new(ValueType::Bool).default(false.into()))
        .param("float64", table_param(ValueType::Any))
        .param(
            "output",
            Param::new(ValueType::Text).default("record".into()),
        )
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: VectorConfig = parse_config(config)?;
        let tables = c.common.tables(cx)?;
        let columns = tables.each("vector-columns", &c.columns, json::names)?;
        let keys = match &c.keys {
            Some(k) => Some(tables.each("vector-keys", k, json::names)?),
            None => None,
        };
        let float64 = match &c.float64 {
            Some(f) => tables.each("vector-float64", f, json::texts)?,
            None => (0..tables.variants.len())
                .map(|_| Arc::new(Vec::new()))
                .collect(),
        };
        let layouts = (0..tables.variants.len())
            .map(|i| {
                layout(
                    &columns[i],
                    keys.as_ref().map(|k| k[i].as_slice()),
                    &float64[i],
                )
                .map(Arc::new)
            })
            .collect::<Fallible<_>>()?;
        drop(tables);
        Ok(Box::new(VectorNode {
            pick: c.common.pick(cx)?,
            from: cx.template(&c.from)?,
            layouts,
            float32: c.float32,
            output: c.output,
        }))
    }
}

fn layout(
    columns: &[Option<String>],
    keys: Option<&[Option<String>]>,
    float64: &[String],
) -> Fallible<Layout> {
    let keys = keys.unwrap_or(columns);
    if keys.len() != columns.len() {
        return Err(format!(
            "vector: {} keys for {} columns",
            keys.len(),
            columns.len()
        ));
    }
    let keep = columns
        .iter()
        .map(|c| c.as_ref().is_some_and(|c| float64.contains(c)))
        .collect();
    let record = Record::new(keys.iter().map(|k| k.as_deref().unwrap_or_default()));
    Ok(Layout {
        names: Names::new(columns),
        keep,
        record,
    })
}

#[async_trait]
impl Node for VectorNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev))
    }
}

impl VectorNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let layout = &self.layouts[self.pick.index(ev)?];
        let records = read::records(&ev.value(&self.from)?);
        let mut xs = layout
            .names
            .floats(&records)
            .map_err(|e| format!("vector: {e}"))?;
        if self.float32 {
            for (x, &keep) in xs.iter_mut().zip(&layout.keep) {
                if !keep {
                    *x = f32r(*x);
                }
            }
        }
        Ok(match self.output {
            Output::List => Table::of_floats(xs),
            Output::Record => layout.record.floats(&xs),
        })
    }
}
