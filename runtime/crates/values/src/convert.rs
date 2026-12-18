//! Rhai values and JSON: scripts' values as JSON (tables included) and
//! JSON as script values.

use rhai::Dynamic;
use rhai::serde::{from_dynamic, to_dynamic};
use serde_json::Value;

pub fn dynamic(value: &Value) -> Result<Dynamic, String> {
    to_dynamic(value).map_err(|e| e.to_string())
}

/// A value scripts can read but not change, handed on without copying.
pub fn shared(value: Dynamic) -> Dynamic {
    value.into_read_only().into_shared()
}

/// A Rhai value as JSON (shared values included).
pub fn json(value: &Dynamic) -> Result<Value, String> {
    // One pass for the usual types, tables included; serde for the rest.
    if let Some(json) = crate::table::direct_json(value) {
        return Ok(json);
    }
    let value = value.flatten_clone();
    // Data tables are unknown to serde: converted only when one is in the way.
    from_dynamic(&value)
        .or_else(|_| from_dynamic(&crate::table::plain(&value)))
        .map_err(|e| e.to_string())
}
