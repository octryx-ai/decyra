//! One sentence of a change message with a stable code and its
//! parameters, so that a caller can translate it (`docs/delivery-contract.md`,
//! workbench).

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub code: &'static str,
    pub params: Map<String, Value>,
    pub message: String,
}

impl Part {
    /// `params` is a JSON object (anything else counts as none).
    pub(crate) fn new(code: &'static str, params: Value, message: impl Into<String>) -> Self {
        let params = match params {
            Value::Object(params) => params,
            _ => Map::new(),
        };
        Self {
            code,
            params,
            message: message.into(),
        }
    }
}
