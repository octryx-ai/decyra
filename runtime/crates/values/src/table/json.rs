//! Rhai values as JSON in one pass, tables included: what serde makes of a
//! value after its tables became plain maps and arrays, without copying the
//! value first. Types serde treats specially (blobs, small integer types,
//! function pointers, timestamps) are left to serde (`None`).

use rhai::{Dynamic, FLOAT, ImmutableString};
use serde_json::{Map, Number, Value};

use super::{Node, Table};

/// `value` as JSON, or `None` when it holds a type only serde converts.
pub fn direct(value: &Dynamic) -> Option<Value> {
    if value.is_shared() {
        return direct(&value.flatten_clone());
    }
    if let Some(scalar) = scalar(value) {
        return Some(scalar);
    }
    if let Some(items) = value.read_lock::<rhai::Array>() {
        return array(items.iter());
    }
    if let Some(map) = value.read_lock::<rhai::Map>() {
        return object(map.iter().map(|(k, v)| (k.as_str(), v)));
    }
    if let Some(state) = value.read_lock::<crate::defaults::State>() {
        return object(state.entries());
    }
    if let Some(m) = value.read_lock::<crate::matrix::Matrix>() {
        return m
            .rows()
            .map(|r| cells(m.spec(), r))
            .collect::<Option<_>>()
            .map(Value::Array);
    }
    let table = value.read_lock::<Table>()?;
    match &*table.0 {
        Node::List(items) => array(items.iter()),
        Node::Floats(values) => Some(Value::Array(values.iter().map(|v| float(*v)).collect())),
        Node::Record(record) => object(record.iter().map(|(k, v)| (k.as_str(), v))),
    }
}

/// Unit, booleans, `INT`, floats, strings and characters.
fn scalar(value: &Dynamic) -> Option<Value> {
    if value.is_unit() {
        return Some(Value::Null);
    }
    if let Ok(b) = value.as_bool() {
        return Some(Value::Bool(b));
    }
    if let Ok(i) = value.as_int() {
        return Some(Value::from(i));
    }
    if let Ok(f) = value.as_float() {
        return Some(float(f));
    }
    if let Some(s) = value.read_lock::<ImmutableString>() {
        return Some(Value::String(s.to_string()));
    }
    value.as_char().ok().map(|c| Value::String(c.to_string()))
}

/// A matrix row; a cell of an `int` column as a JSON integer when it is a
/// whole number, as the column's type says.
fn cells(spec: &crate::matrix::MatrixSpec, row: &[Dynamic]) -> Option<Value> {
    (row.iter().enumerate())
        .map(|(i, v)| {
            let int = spec
                .is_int(i)
                .then(|| v.as_float().ok().and_then(crate::loose::whole));
            match int.flatten() {
                Some(i) => Some(Value::from(i)),
                None => direct(v),
            }
        })
        .collect::<Option<_>>()
        .map(Value::Array)
}

fn array<'a>(items: impl Iterator<Item = &'a Dynamic>) -> Option<Value> {
    items.map(direct).collect::<Option<_>>().map(Value::Array)
}

fn object<'a>(entries: impl Iterator<Item = (&'a str, &'a Dynamic)>) -> Option<Value> {
    entries
        .map(|(k, v)| Some((k.to_owned(), direct(v)?)))
        .collect::<Option<Map<_, _>>>()
        .map(Value::Object)
}

/// A float as serde writes it into JSON: NaN and infinities become null.
fn float(v: FLOAT) -> Value {
    Number::from_f64(v).map_or(Value::Null, Value::Number)
}
