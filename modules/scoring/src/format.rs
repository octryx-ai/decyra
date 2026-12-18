//! Block `format`: many values at once in the form another system reads
//! them. Values come by name from records (a later record wins a name):
//! the declared `columns` in order, or every field of the records. Each
//! value: missing and NaN become `()`; unless `asIs`, booleans and
//! integers become numbers, and a number is written as `numbers` says
//! (`exact` names stay as they are):
//! - `asIs`: unchanged (only NaN becomes `()`);
//! - `float32`: the float32 value with 9 significant digits, read back
//!   (Python's `float(f'{np.float32(x):.9g}')`);
//! - `repr`: Python's `repr` as text;
//! - `g6`: the text of `str(float(f'{x:.6g}'))`; an integer stays
//!   `str(int)`, a boolean becomes `true` / `false`.
//!
//! `only` keeps just these names, whatever their case; a name the records
//! do not have is left out. Texts stay texts. The value is a record, or
//! with `output: list` a list in the order of `columns`.

mod all;
mod one;

use std::sync::RwLock;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Table, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Record, contract, table_param};
use crate::json;
use crate::read::{self, Names};
use crate::tables::Fallible;

use all::Merged;
use one::Numbers;

pub(crate) struct FormatType;

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Output {
    #[default]
    Record,
    List,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FormatConfig {
    #[serde(flatten)]
    common: Common,
    /// The record (or list of records) the values are read from by name; a later record wins a
    /// name.
    from: Value,
    /// The names, in order (a list or a table reference); without it every field of the records.
    #[serde(default)]
    columns: Option<Value>,
    /// How a number is written: `asIs`, `float32` (9 significant digits, read back), `repr`
    /// (Python's `repr` as text) or `g6`.
    #[serde(default)]
    numbers: Numbers,
    /// Names whose numbers stay as they are.
    #[serde(default)]
    exact: Vec<String>,
    /// Output only these names, whatever their case.
    #[serde(default)]
    only: Option<Vec<String>>,
    /// `record` (the default) or `list` (in the order of `columns`).
    #[serde(default)]
    output: Output,
}

/// The declared columns: the names to read, which stay exact, and the
/// output record.
struct Declared {
    names: Names,
    exact: Vec<bool>,
    record: Record,
    /// A name the records do not have is left out (with `only`).
    drop_missing: bool,
}

struct FormatNode {
    from: Template,
    declared: Option<Declared>,
    numbers: Numbers,
    exact: Vec<String>,
    only: Option<Vec<String>>,
    output: Output,
    merged: RwLock<Vec<Merged>>,
}

impl NodeType for FormatType {
    fn kind(&self) -> &'static str {
        "format"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FormatConfig>()
    }

    fn contract(&self) -> Contract {
        contract(
            "format",
            "Many values at once as another system reads them (float32 with 9 digits, Python repr, g6)",
        )
        .input("from", ValueType::Any)
        .param("columns", table_param(ValueType::Any))
        .param(
            "numbers",
            Param::new(ValueType::Text).default("asIs".into()),
        )
        .param(
            "exact",
            Param::new(ValueType::List).default(Value::Array(Vec::new())),
        )
        .param("only", Param::new(ValueType::List).optional())
        .param(
            "output",
            Param::new(ValueType::Text).default("record".into()),
        )
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: FormatConfig = parse_config(config)?;
        if c.common.variants.len() > 1 {
            return Err("format: takes no variants".into());
        }
        let tables = c.common.tables(cx)?;
        let declared = match &c.columns {
            Some(v) => {
                let names = tables
                    .each("format-columns", v, json::names)?
                    .swap_remove(0);
                Some(declared(&names, &c))
            }
            None if c.output == Output::List => {
                return Err("format: `output: list` needs `columns`".into());
            }
            None => None,
        };
        drop(tables);
        Ok(Box::new(FormatNode {
            from: cx.template(&c.from)?,
            declared,
            numbers: c.numbers,
            exact: c.exact,
            only: c.only,
            output: c.output,
            merged: RwLock::default(),
        }))
    }
}

/// The declared columns `only` keeps, with the names that stay exact and
/// the output record.
fn declared(names: &[Option<String>], c: &FormatConfig) -> Declared {
    let wanted = |n: &Option<String>| match &c.only {
        Some(only) => n
            .as_deref()
            .is_some_and(|n| only.iter().any(|o| o.eq_ignore_ascii_case(n))),
        None => true,
    };
    let names: Vec<Option<String>> = names.iter().filter(|n| wanted(n)).cloned().collect();
    Declared {
        exact: names
            .iter()
            .map(|n| n.as_deref().is_some_and(|n| c.exact.iter().any(|e| e == n)))
            .collect(),
        record: Record::new(names.iter().map(|n| n.as_deref().unwrap_or_default())),
        names: Names::new(&names),
        drop_missing: c.only.is_some(),
    }
}

#[async_trait]
impl Node for FormatNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("format: {e}")))
    }
}

impl FormatNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let records = read::records(&ev.value(&self.from)?);
        let Some(d) = &self.declared else {
            return self.all(&records);
        };
        let values = d.names.values(&records)?;
        let out: Vec<Option<Dynamic>> = (values.iter().zip(&d.exact))
            .map(|(v, &exact)| match v {
                Some(v) => one::one(self.numbers, v, exact).map(Some),
                None if d.drop_missing => Ok(None),
                None => Ok(Some(Dynamic::UNIT)),
            })
            .collect::<Fallible<_>>()?;
        Ok(match self.output {
            Output::List => Table::of_list(out.into_iter().flatten().collect()),
            Output::Record => d.record.of_some(out.into_iter()),
        })
    }
}
