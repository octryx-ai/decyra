//! Text, numbers and booleans; numbers and booleans also arrive as text.

use decyra_sdk::{FieldType, Registry};
use serde_json::{Number, Value, json};

pub(crate) fn register(registry: &mut Registry) {
    registry.field_type(Text);
    registry.field_type(Numeric(false));
    registry.field_type(Numeric(true));
    registry.field_type(Boolean);
}

struct Text;

impl FieldType for Text {
    fn kind(&self) -> &'static str {
        "text"
    }
    fn specificity(&self) -> u8 {
        0
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        match value {
            Value::String(s) => Ok(json!(s.trim())),
            Value::Number(n) => Ok(json!(n.to_string())),
            _ => Err("not text".into()),
        }
    }
}

/// `number`, or `integer` when `.0` is true.
struct Numeric(bool);

impl FieldType for Numeric {
    fn kind(&self) -> &'static str {
        if self.0 { "integer" } else { "number" }
    }
    fn schema(&self) -> Value {
        json!({"type": self.kind()})
    }
    fn specificity(&self) -> u8 {
        if self.0 { 15 } else { 10 }
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let number = match value {
            Value::Number(n) => Some(n.clone()),
            Value::String(s) => parse(s.trim()),
            _ => None,
        };
        let integer = |n: &Number| n.is_i64() || n.is_u64();
        match number {
            Some(n) if !self.0 || integer(&n) => Ok(Value::Number(n)),
            Some(_) => Err("not a whole number".into()),
            None => Err("not a number".into()),
        }
    }
}

/// Integers stay integers; anything else finite becomes a float.
fn parse(text: &str) -> Option<Number> {
    text.parse::<i64>()
        .ok()
        .map(Number::from)
        .or_else(|| text.parse::<f64>().ok().and_then(Number::from_f64))
}

struct Boolean;

impl FieldType for Boolean {
    fn kind(&self) -> &'static str {
        "boolean"
    }
    fn schema(&self) -> Value {
        json!({"type": "boolean"})
    }
    fn specificity(&self) -> u8 {
        20
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        match value {
            Value::Bool(b) => Ok(json!(b)),
            Value::String(s) if s.trim().eq_ignore_ascii_case("true") => Ok(json!(true)),
            Value::String(s) if s.trim().eq_ignore_ascii_case("false") => Ok(json!(false)),
            _ => Err("not true or false".into()),
        }
    }
}
