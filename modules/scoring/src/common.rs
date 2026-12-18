//! What every scoring block shares: the variant an event picks, the
//! common parameters of the contract, and output values.

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Eval, Template};
use serde_json::Value;

use crate::tables::{Fallible, Tables};

pub(crate) use decyra_models::record::Record;

/// The common part of a block's config.
#[derive(serde::Deserialize, schemars::JsonSchema, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Common {
    /// The variant of this event (a text naming one of `variants`).
    #[serde(default)]
    pub variant: Option<Value>,
    /// The variants with tables of their own; `{variant}` in a table path
    /// stands for each.
    #[serde(default)]
    pub variants: Vec<String>,
    /// The file `#…` references point into.
    #[serde(default)]
    pub table: Option<String>,
}

/// Picks the variant of an event.
pub(crate) struct Pick {
    variants: Vec<String>,
    input: Option<Template>,
}

impl Common {
    pub fn tables<'c, 'a>(&self, cx: &'c CompileCx<'a>) -> Fallible<Tables<'c, 'a>> {
        Tables::new(cx, self.table.as_deref(), &self.variants)
    }

    pub fn pick(&self, cx: &mut CompileCx<'_>) -> Fallible<Pick> {
        if self.variants.len() > 1 && self.variant.is_none() {
            return Err("several `variants` need the input `variant`".into());
        }
        let input = match &self.variant {
            Some(v) if self.variants.len() > 1 => Some(cx.template(v)?),
            _ => None,
        };
        Ok(Pick {
            variants: self.variants.clone(),
            input,
        })
    }
}

impl Pick {
    /// The index of the event's variant (0 without variants).
    pub fn index(&self, ev: &mut Eval<'_>) -> Fallible<usize> {
        let Some(input) = &self.input else {
            return Ok(0);
        };
        let value = ev.value(input)?;
        let name = crate::read::text(&value).ok_or("variant: expected a text")?;
        Tables::pick(&self.variants, &name)
    }
}

/// The contract with the common inputs and parameters.
pub(crate) fn contract(name: &str, description: &str) -> Contract {
    let mut c = Contract::new(name, "1.0.0")
        .input("variant", ValueType::Text)
        .param("variants", Param::new(ValueType::List).optional())
        .param("table", Param::new(ValueType::Text).optional());
    c.description = Some(description.to_owned());
    if let Some(port) = c.inputs.get_mut("variant") {
        port.optional = true;
    }
    c.open_outputs = true;
    c
}

/// A parameter that is a literal or a table reference (`file#/pointer`).
pub(crate) fn table_param(kind: ValueType) -> Param {
    Param::new(kind).optional()
}
