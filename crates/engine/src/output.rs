//! A node's output, kept as JSON, as a read-only table for scripts, or both.
//! Each form is built at most once, when first needed: Rhai nodes pass their
//! values on without a JSON round trip, JSON is built only at the edges.
//! Tables need no lock, so nodes that read the same output can run at once.

use std::sync::OnceLock;

use decyra_sdk::{Table, scripts};
use rhai::Dynamic;
use serde_json::Value;

pub(crate) struct Output {
    json: OnceLock<Value>,
    rhai: OnceLock<Dynamic>,
}

impl Output {
    pub fn json(value: Value) -> Self {
        Self {
            json: OnceLock::from(value),
            rhai: OnceLock::new(),
        }
    }

    pub fn rhai(value: Dynamic) -> Self {
        Self {
            json: OnceLock::new(),
            rhai: OnceLock::from(Table::freeze(value)),
        }
    }

    /// A value that is read-only already (a table).
    pub fn shared(value: Dynamic) -> Self {
        Self {
            json: OnceLock::new(),
            rhai: OnceLock::from(value),
        }
    }

    /// The value for scripts: a table, so handing it on copies nothing.
    pub fn to_rhai(&self) -> Dynamic {
        self.rhai
            .get_or_init(|| Table::of(self.json.get().unwrap_or(&Value::Null)))
            .clone()
    }

    /// The value as JSON; fails for Rhai values without a JSON form.
    pub fn to_json(&self) -> Result<Value, String> {
        if let Some(json) = self.json.get() {
            return Ok(json.clone());
        }
        let rhai = self.rhai.get().cloned().unwrap_or_default();
        let json = scripts::json(&rhai)?;
        Ok(self.json.get_or_init(|| json).clone())
    }
}
