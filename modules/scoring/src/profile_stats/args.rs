//! The arguments of a `profile_stats` spec, read with errors that name them.

use serde_json::Value;

use crate::json;
use crate::tables::Fallible;

/// The text of a required member.
pub(super) fn text(v: &Value, key: &str) -> Fallible<String> {
    let found = v.get(key).ok_or_else(|| format!("needs '{key}'"))?;
    json::text(found).map_err(|_| format!("'{key}': expected a text, found {found}"))
}

/// A required number.
pub(super) fn number(v: &Value, key: &str) -> Fallible<f64> {
    let found = v.get(key).ok_or_else(|| format!("needs '{key}'"))?;
    found
        .as_f64()
        .ok_or_else(|| format!("'{key}': expected a number, found {found}"))
}

/// A required key: a text, a number or a boolean, or an expression.
pub(super) fn key(v: &Value, name: &str) -> Fallible<Value> {
    let found = v.get(name).ok_or_else(|| format!("needs '{name}'"))?;
    if found.is_string() || found.is_number() || found.is_boolean() {
        return Ok(found.clone());
    }
    Err(format!(
        "'{name}': expected a text, number or boolean, found {found}"
    ))
}

/// A required value: a number or an expression.
pub(super) fn value(v: &Value, name: &str) -> Fallible<Value> {
    let found = v.get(name).ok_or_else(|| format!("needs '{name}'"))?;
    if found.is_number() || found.as_str().is_some_and(|t| t.contains("${")) {
        return Ok(found.clone());
    }
    Err(format!(
        "'{name}': expected a number or an expression, found {found}"
    ))
}

/// An optional list of texts.
pub(super) fn texts(v: &Value, name: &str) -> Fallible<Vec<String>> {
    match v.get(name) {
        None => Ok(Vec::new()),
        Some(found) => json::texts(found)
            .map_err(|_| format!("'{name}': expected a list of texts, found {found}")),
    }
}

/// An optional count.
pub(super) fn count(v: &Value, name: &str) -> Fallible<Option<usize>> {
    match v.get(name) {
        None => Ok(None),
        Some(found) => json::index(found)
            .map(Some)
            .map_err(|_| format!("'{name}': expected a count, found {found}")),
    }
}
