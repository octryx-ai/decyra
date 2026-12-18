//! Reading table values: numbers as scripts read them, lists, texts.

use serde_json::Value;

use crate::tables::Fallible;

/// A number (integer or float); anything else, `null` included, is NaN.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn number(v: &Value) -> f64 {
    v.as_i64()
        .map_or_else(|| v.as_f64().unwrap_or(f64::NAN), |i| i as f64)
}

pub(crate) fn list(v: &Value) -> Fallible<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "expected a list".to_owned())
}

pub(crate) fn field<'a>(v: &'a Value, key: &str) -> Fallible<&'a Value> {
    v.get(key).ok_or_else(|| format!("no field '{key}'"))
}

pub(crate) fn floats(v: &Value) -> Fallible<Vec<f64>> {
    Ok(list(v)?.iter().map(number).collect())
}

pub(crate) fn text(v: &Value) -> Fallible<String> {
    v.as_str()
        .map(str::to_owned)
        .ok_or_else(|| "expected a text".to_owned())
}

pub(crate) fn texts(v: &Value) -> Fallible<Vec<String>> {
    list(v)?.iter().map(text).collect()
}

/// Names of values; one that is not a text names nothing (`None`).
pub(crate) fn names(v: &Value) -> Fallible<Vec<Option<String>>> {
    Ok(list(v)?
        .iter()
        .map(|n| n.as_str().map(str::to_owned))
        .collect())
}

pub(crate) fn bools(v: &Value) -> Fallible<Vec<bool>> {
    (list(v)?.iter())
        .map(|b| b.as_bool().ok_or_else(|| "expected a boolean".to_owned()))
        .collect()
}

pub(crate) fn index(v: &Value) -> Fallible<usize> {
    v.as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .ok_or_else(|| "expected a count or an index".to_owned())
}

pub(crate) fn indices(v: &Value) -> Fallible<Vec<usize>> {
    list(v)?.iter().map(index).collect()
}

/// Rows of numbers (a matrix).
pub(crate) fn rows(v: &Value) -> Fallible<Vec<Vec<f64>>> {
    list(v)?.iter().map(floats).collect()
}

/// Index lists, each index below `bound`.
pub(crate) fn groups(v: &Value, bound: usize) -> Fallible<Vec<Vec<usize>>> {
    let out: Vec<Vec<usize>> = list(v)?.iter().map(indices).collect::<Fallible<_>>()?;
    if out.iter().flatten().any(|&i| i >= bound) {
        return Err(format!("a group names an index beyond {bound} values"));
    }
    Ok(out)
}
