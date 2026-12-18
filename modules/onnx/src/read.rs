//! Reading pipeline values as numbers: numbers as they are (NaN and ±inf
//! kept), booleans 1 / 0, `()` missing; lists and records as script
//! arrays and maps or as shared tables.

use decyra_sdk::Table;
use rhai::{Dynamic, INT};

/// A number, `None` for a missing value; anything else is an error.
#[allow(clippy::cast_precision_loss)] // integers above 2^53 are no model input
pub(crate) fn number(value: &Dynamic) -> Result<Option<f64>, String> {
    if value.is_unit() {
        return Ok(None);
    }
    if let Ok(x) = value.as_float() {
        return Ok(Some(x));
    }
    if let Ok(i) = value.as_int() {
        return Ok(Some(i as f64));
    }
    if let Ok(b) = value.as_bool() {
        return Ok(Some(if b { 1.0 } else { 0.0 }));
    }
    Err(format!("expected a number, found {}", value.type_name()))
}

/// The items of a list; `()` is an empty list (e.g. no profile yet).
pub(crate) fn items(value: &Dynamic) -> Result<Vec<Dynamic>, String> {
    if value.is_unit() {
        return Ok(Vec::new());
    }
    if let Some(table) = value.read_lock::<Table>()
        && table.slots().is_none()
    {
        return Ok(table.values());
    }
    if let Some(array) = value.read_lock::<rhai::Array>() {
        return Ok(array.clone());
    }
    Err(format!("expected a list, found {}", value.type_name()))
}

/// Element `index` of a list (`()` when it has none).
pub(crate) fn at(value: &Dynamic, index: usize) -> Result<Dynamic, String> {
    let i = INT::try_from(index).map_err(|_| "index out of range")?;
    if let Some(table) = value.read_lock::<Table>() {
        return Ok(table.at(i).unwrap_or(Dynamic::UNIT));
    }
    if let Some(array) = value.read_lock::<rhai::Array>() {
        return Ok(array.get(index).cloned().unwrap_or(Dynamic::UNIT));
    }
    Err(format!("expected a list, found {}", value.type_name()))
}

/// Field `name` of a record (`()` when it has none or the record is `()`).
pub(crate) fn field(value: &Dynamic, name: &str) -> Result<Dynamic, String> {
    if value.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    if let Some(table) = value.read_lock::<Table>()
        && table.slots().is_some()
    {
        return Ok(table.get(name));
    }
    if let Some(map) = value.read_lock::<rhai::Map>() {
        return Ok(map.get(name).cloned().unwrap_or(Dynamic::UNIT));
    }
    Err(format!("expected a record, found {}", value.type_name()))
}

/// The numbers of a value into `out`: by `fields` from a record, every
/// item of a list, or one number; a missing number is `missing`.
pub(crate) fn numbers(
    value: &Dynamic,
    fields: Option<&[String]>,
    missing: f64,
    out: &mut Vec<f64>,
) -> Result<(), String> {
    let one = |v: &Dynamic| number(v).map(|x| x.unwrap_or(missing));
    if let Some(fields) = fields {
        for name in fields {
            let x = one(&field(value, name)?).map_err(|e| format!("field '{name}': {e}"))?;
            out.push(x);
        }
        return Ok(());
    }
    if let Some(floats) = value
        .read_lock::<Table>()
        .and_then(|t| t.floats().map(<[f64]>::to_vec))
    {
        out.extend(floats);
        return Ok(());
    }
    if value.is_array() || value.is::<Table>() {
        for item in items(value)? {
            out.push(one(&item)?);
        }
        return Ok(());
    }
    out.push(one(value)?);
    Ok(())
}
