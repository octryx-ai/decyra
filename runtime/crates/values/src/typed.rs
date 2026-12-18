//! Typed config fields from text: a number or boolean field may be given as
//! text, e.g. `concurrency: "${setting:insert-concurrency}"`, which becomes
//! text when the setting is filled in. The text is read as the field's type
//! when the config is parsed (at load); text that is no number or boolean
//! still fails, with the field's path. Text fields stay text.

use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_path_to_error::Segment;

/// Most text fields one config converts (each conversion parses again).
const MAX_CONVERSIONS: usize = 64;

/// Parses `value` as `T`, reading text as a number or boolean where `T`
/// wants one.
pub fn parse<T: DeserializeOwned>(mut value: Value) -> Result<T, String> {
    for _ in 0..=MAX_CONVERSIONS {
        match serde_path_to_error::deserialize::<_, T>(value.clone()) {
            Ok(parsed) => return Ok(parsed),
            Err(error) => {
                let wanted_scalar = error
                    .inner()
                    .to_string()
                    .starts_with("invalid type: string");
                if !(wanted_scalar && convert(&mut value, error.path())) {
                    return Err(describe(&error));
                }
            }
        }
    }
    Err("too many text values for typed fields".into())
}

fn describe(error: &serde_path_to_error::Error<serde_json::Error>) -> String {
    let path = error.path().to_string();
    if path == "." {
        error.inner().to_string()
    } else {
        format!("{path}: {}", error.inner())
    }
}

/// Replaces the text at `path` by the number or boolean it spells; false
/// when there is none.
fn convert(value: &mut Value, path: &serde_path_to_error::Path) -> bool {
    let mut at = value;
    for segment in path {
        let next = match (segment, at) {
            (Segment::Map { key }, Value::Object(map)) => map.get_mut(key),
            (Segment::Seq { index }, Value::Array(items)) => items.get_mut(*index),
            _ => None,
        };
        let Some(next) = next else { return false };
        at = next;
    }
    let Value::String(text) = at else {
        return false;
    };
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(scalar @ (Value::Number(_) | Value::Bool(_))) => {
            *at = scalar;
            true
        }
        _ => false,
    }
}
