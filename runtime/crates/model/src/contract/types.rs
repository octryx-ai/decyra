//! Value types of the configuration model.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ValueType {
    Number,
    Text,
    Bool,
    List,
    /// A list of numbers.
    Vector,
    Record,
    /// Not typed (node types without declared outputs, `event`, `meta`).
    Any,
}

impl ValueType {
    /// True when a value of type `found` may go where `self` is expected:
    /// the same type, `any` on either side, or a vector for a list.
    pub fn accepts(self, found: ValueType) -> bool {
        self == found
            || self == Self::Any
            || found == Self::Any
            || (self == Self::List && found == Self::Vector)
    }

    /// True when the literal `value` has this type (`null` never does).
    pub fn admits(self, value: &Value) -> bool {
        match self {
            Self::Number => value.is_number(),
            Self::Text => value.is_string(),
            Self::Bool => value.is_boolean(),
            Self::List => value.is_array(),
            Self::Vector => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_number)),
            Self::Record => value.is_object(),
            Self::Any => !value.is_null(),
        }
    }

    /// The type of a literal, for messages.
    pub fn of(value: &Value) -> &'static str {
        match value {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "text",
            Value::Array(_) => "list",
            Value::Object(_) => "record",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Text => "text",
            Self::Bool => "bool",
            Self::List => "list",
            Self::Vector => "vector",
            Self::Record => "record",
            Self::Any => "any",
        }
    }

    /// JSON Schema of a literal of this type.
    pub fn schema(self) -> Value {
        let kind = match self {
            Self::Number => "number",
            Self::Text => "string",
            Self::Bool => "boolean",
            Self::List | Self::Vector => "array",
            Self::Record => "object",
            Self::Any => return serde_json::json!({}),
        };
        serde_json::json!({ "type": kind })
    }
}

impl fmt::Display for ValueType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
