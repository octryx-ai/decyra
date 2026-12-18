//! Read-only data for scripts, shared without copying: a tree built once from
//! JSON (a `data` node's file) whose clone is a reference count. Scripts read
//! it like a map or an array (`t.a[i]`, `t["k"]`, `?.`, `len`, `keys`,
//! `contains`, `for`); nothing can change it. Lists of floats are kept as
//! `f64` slices for native functions. Integers stay integers (they index).
//! Node results become tables too (`Table::freeze`): Rhai's shared values
//! take a write lock on every access, tables need none.

mod json;
mod native;
mod path;
mod record;
mod script;
mod settle;

pub use json::direct as direct_json;
pub use record::Fields;
pub use record::Record;
pub use script::{as_array, as_map};
pub use script::{plain, register};

use std::sync::Arc;

use rhai::{Array, Dynamic, FLOAT, INT, ImmutableString};
use serde_json::{Map, Number, Value};

/// A shared read-only tree; cloning it copies nothing.
#[derive(Clone)]
pub struct Table(pub Arc<Node>);

#[derive(Clone)]
pub enum Node {
    List(Vec<Dynamic>),
    Floats(Vec<FLOAT>),
    Record(Record),
}

impl Table {
    /// The tree of a JSON value: objects and arrays become tables, other
    /// values their Rhai form.
    pub fn of(value: &Value) -> Dynamic {
        match value {
            Value::Null => Dynamic::UNIT,
            Value::Bool(b) => Dynamic::from_bool(*b),
            Value::Number(n) => number(n),
            Value::String(s) => Dynamic::from(s.clone()),
            Value::Array(items) if !items.is_empty() && items.iter().all(is_float) => {
                let floats = items.iter().filter_map(Value::as_f64).collect();
                Dynamic::from(Self(Arc::new(Node::Floats(floats))))
            }
            Value::Array(items) => Dynamic::from(Self(Arc::new(Node::List(
                items.iter().map(Self::of).collect(),
            )))),
            Value::Object(map) => {
                let shape = record::shape(map.keys().map(String::as_str));
                let record = shape.record(map.values().map(Self::of));
                Dynamic::from(Self(Arc::new(Node::Record(record))))
            }
        }
    }

    /// A map with known fields (`Fields`): slot `i` holds the value of the
    /// `i`-th field, an empty slot is a missing key. Updating `values` in
    /// place (`Arc::make_mut`) is cheap while no record holds them.
    pub fn record(fields: Arc<Fields>, values: Arc<Vec<Option<Dynamic>>>) -> Dynamic {
        Dynamic::from(Self(Arc::new(Node::Record(Record::new(fields, values)))))
    }

    /// A list of floats (NaN and ±inf kept), for native blocks.
    pub fn of_floats(values: Vec<FLOAT>) -> Dynamic {
        Dynamic::from(Self(Arc::new(Node::Floats(values))))
    }

    /// A list of script values (each as it is), for native blocks.
    pub fn of_list(items: Vec<Dynamic>) -> Dynamic {
        Dynamic::from(Self(Arc::new(Node::List(items))))
    }

    /// The fields and value slots of a map table (`Fields::slot` gives the
    /// slot of a name), for native blocks that read many values by name.
    pub fn slots(&self) -> Option<(&Arc<Fields>, &[Option<Dynamic>])> {
        match &*self.0 {
            Node::Record(record) => Some(record.slots()),
            _ => None,
        }
    }

    /// The floats of a list of floats, for native functions.
    pub fn floats(&self) -> Option<&[FLOAT]> {
        match &*self.0 {
            Node::Floats(values) => Some(values),
            _ => None,
        }
    }

    pub fn len(&self) -> usize {
        match &*self.0 {
            Node::List(items) => items.len(),
            Node::Floats(values) => values.len(),
            Node::Record(record) => record.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Element `index` of a list (negative counts from the end, as for
    /// arrays); `None` when out of bounds or not a list.
    pub fn at(&self, index: INT) -> Option<Dynamic> {
        let len = INT::try_from(self.len()).ok()?;
        let i = usize::try_from(if index < 0 { len + index } else { index }).ok()?;
        match &*self.0 {
            Node::List(items) => items.get(i).cloned(),
            Node::Floats(values) => values.get(i).map(|v| Dynamic::from_float(*v)),
            Node::Record(_) => None,
        }
    }

    /// Whether it is a record (fields by name), not a list.
    pub fn is_record(&self) -> bool {
        matches!(&*self.0, Node::Record(_))
    }

    /// The value under `key` of a map; `()` when absent or not a map.
    pub fn get(&self, key: &str) -> Dynamic {
        match &*self.0 {
            Node::Record(record) => record.get(key).cloned().unwrap_or(Dynamic::UNIT),
            _ => Dynamic::UNIT,
        }
    }

    /// Keys of a map in order; empty for a list.
    pub fn keys(&self) -> Array {
        match &*self.0 {
            Node::Record(record) => record.iter().map(|(k, _)| k.clone().into()).collect(),
            _ => Array::new(),
        }
    }

    /// The elements of a list, or the values of a map, as Rhai values.
    pub fn values(&self) -> Array {
        match &*self.0 {
            Node::List(items) => items.clone(),
            Node::Floats(values) => values.iter().map(|v| Dynamic::from_float(*v)).collect(),
            Node::Record(record) => record.iter().map(|(_, v)| v.clone()).collect(),
        }
    }

    /// The key of a map, or an equal element of a list.
    pub fn contains(&self, x: &Dynamic) -> bool {
        match &*self.0 {
            Node::Record(record) => x
                .read_lock::<ImmutableString>()
                .is_some_and(|k| record.get(k.as_str()).is_some()),
            Node::Floats(values) => as_number(x).is_some_and(|f| values.contains(&f)),
            Node::List(items) => items.iter().any(|item| same(item, x)),
        }
    }

    /// The tree as JSON (for outputs and simulation); NaN and infinities have
    /// no JSON form and become null.
    pub fn to_json(&self) -> Value {
        match &*self.0 {
            Node::List(items) => Value::Array(items.iter().map(json).collect()),
            Node::Floats(values) => Value::Array(values.iter().map(|v| float_json(*v)).collect()),
            Node::Record(record) => Value::Object(
                (record.iter())
                    .map(|(k, v)| (k.to_string(), json(v)))
                    .collect::<Map<_, _>>(),
            ),
        }
    }
}

impl IntoIterator for Table {
    type Item = Dynamic;
    type IntoIter = std::vec::IntoIter<Dynamic>;

    fn into_iter(self) -> Self::IntoIter {
        self.values().into_iter()
    }
}

fn is_float(value: &Value) -> bool {
    value.as_number().is_some_and(Number::is_f64)
}

fn number(n: &Number) -> Dynamic {
    n.as_i64().map_or_else(
        || Dynamic::from_float(n.as_f64().unwrap_or(FLOAT::NAN)),
        Dynamic::from_int,
    )
}

#[allow(clippy::cast_precision_loss)]
fn as_number(x: &Dynamic) -> Option<FLOAT> {
    x.as_float()
        .ok()
        .or_else(|| x.as_int().ok().map(|i| i as FLOAT))
}

/// Equality of scalars as scripts compare them: numbers across int and float,
/// floats exactly (IEEE, as `ieee.rs` registers `==`).
#[allow(clippy::float_cmp)]
fn same(a: &Dynamic, b: &Dynamic) -> bool {
    if let (Ok(x), Ok(y)) = (a.as_int(), b.as_int()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (as_number(a), as_number(b)) {
        return x == y;
    }
    match (
        a.read_lock::<ImmutableString>(),
        b.read_lock::<ImmutableString>(),
    ) {
        (Some(x), Some(y)) => *x == *y,
        _ => {
            a.is_unit() && b.is_unit()
                || a.as_bool()
                    .ok()
                    .zip(b.as_bool().ok())
                    .is_some_and(|(x, y)| x == y)
        }
    }
}

fn float_json(v: FLOAT) -> Value {
    Number::from_f64(v).map_or(Value::Null, Value::Number)
}

/// A table element as JSON.
fn json(value: &Dynamic) -> Value {
    if let Some(table) = value.read_lock::<Table>() {
        return table.to_json();
    }
    if let Ok(v) = value.as_float() {
        return float_json(v);
    }
    if let Ok(v) = value.as_int() {
        return Value::from(v);
    }
    if let Ok(v) = value.as_bool() {
        return Value::Bool(v);
    }
    value
        .read_lock::<ImmutableString>()
        .map_or(Value::Null, |s| Value::String(s.to_string()))
}

/// The fields of a map or map table, in the table's order (a Rhai map's
/// keys are sorted); `None` for anything else.
pub fn entries(value: &Dynamic) -> Option<Vec<(ImmutableString, Dynamic)>> {
    if let Some(t) = value.read_lock::<Table>() {
        return match &*t.0 {
            Node::Record(r) => Some(r.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
            _ => None,
        };
    }
    let map = value.read_lock::<rhai::Map>()?;
    Some(
        map.iter()
            .map(|(k, v)| (k.as_str().into(), v.clone()))
            .collect(),
    )
}
