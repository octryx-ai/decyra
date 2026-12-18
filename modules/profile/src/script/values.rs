//! Plain values for feature scripts: Python's `float()` and truthiness, lists
//! in either form (array or table), distances.

// Rhai passes registered arguments by value; borrowing is not an option.
#![allow(clippy::needless_pass_by_value)]

use rhai::{Array, Dynamic, FLOAT};

use super::{map, num};

/// Python's `float()`: numbers, booleans and numeric text; `()` otherwise.
pub fn number(value: Dynamic) -> Dynamic {
    if let Ok(b) = value.as_bool() {
        return Dynamic::from(if b { 1.0 } else { 0.0 });
    }
    if let Some(x) = num(&value) {
        return Dynamic::from(x);
    }
    let Ok(text) = value.into_immutable_string() else {
        return Dynamic::UNIT;
    };
    let text = text.trim();
    let digits_only_underscores =
        !text.starts_with('_') && !text.ends_with('_') && !text.contains("__");
    let cleaned = if digits_only_underscores {
        text.replace('_', "")
    } else {
        text.to_owned()
    };
    cleaned
        .parse::<FLOAT>()
        .map_or(Dynamic::UNIT, Dynamic::from)
}

/// Python's truthiness as 1.0 / 0.0; `()` stays missing.
pub(super) fn flag(value: Dynamic) -> Dynamic {
    if value.is_unit() {
        return Dynamic::UNIT;
    }
    let truthy = if let Ok(b) = value.as_bool() {
        b
    } else if let Some(x) = num(&value) {
        x != 0.0
    } else if let Some(m) = map(&value) {
        !m.is_empty()
    } else if let Some(a) = decyra_sdk::as_array(&value) {
        !a.is_empty()
    } else {
        value.into_immutable_string().is_ok_and(|s| !s.is_empty())
    };
    Dynamic::from(if truthy { 1.0 } else { 0.0 })
}

/// An array or a list table (event and node values are tables).
pub(super) fn list(value: &Dynamic) -> Result<Array, Box<rhai::EvalAltResult>> {
    decyra_sdk::as_array(value)
        .ok_or_else(|| format!("expected a list, not {}", value.type_name()).into())
}

/// Great-circle distance in km between two `[lat, lon]`, one decimal.
pub(super) fn km(from: &Array, to: &Array) -> Dynamic {
    let radians = |v: &Array, i: usize| v.get(i).and_then(num).unwrap_or(0.0).to_radians();
    let (lat1, lon1) = (radians(from, 0), radians(from, 1));
    let (lat2, lon2) = (radians(to, 0), radians(to, 1));
    let half = ((lat2 - lat1) / 2.0).sin().powi(2)
        + lat1.cos() * lat2.cos() * ((lon2 - lon1) / 2.0).sin().powi(2);
    let distance = 2.0 * 6371.0 * half.sqrt().min(1.0).asin();
    // Python's round(x, 1): correctly rounded from the exact binary value.
    Dynamic::from(
        format!("{distance:.1}")
            .parse::<FLOAT>()
            .unwrap_or(distance),
    )
}
