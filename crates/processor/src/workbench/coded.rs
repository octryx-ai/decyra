//! A fixed workbench message with a stable code and its parameters next to
//! the English text, so that the caller can translate it.

use serde_json::{Map, Value, json};

#[derive(Debug)]
pub(crate) struct Coded {
    pub code: &'static str,
    pub params: Map<String, Value>,
    pub message: String,
}

impl Coded {
    /// `params` is a JSON object.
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

    pub(crate) fn problem(&self) -> Value {
        json!({"code": self.code, "params": self.params, "message": self.message})
    }
}

impl std::fmt::Display for Coded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Coded {}

/// A coded message about what the request asks of the draft (a name it
/// does not have), found only once the draft is loaded: 400, not 422.
#[derive(Debug)]
pub(crate) struct BadRequest(pub Coded);

impl std::fmt::Display for BadRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for BadRequest {}
