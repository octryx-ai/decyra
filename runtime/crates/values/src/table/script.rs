//! Tables in scripts: the type and its functions, node results frozen into
//! tables, and plain Rhai values for code that needs maps and arrays.

use std::sync::Arc;

use rhai::{
    Array, Dynamic, EvalAltResult, FnPtr, INT, ImmutableString, NativeCallContext, Position,
};

use super::{Node, Table};

impl Table {
    /// `value` with every map and array inside turned into tables (a node's
    /// result, handed on read-only); shared values are unwrapped first.
    pub fn freeze(value: Dynamic) -> Dynamic {
        let value = value.flatten();
        if let Some(state) = value.read_lock::<crate::defaults::State>() {
            return state.freeze();
        }
        if value.is_map() {
            let map = value.cast::<rhai::Map>();
            let shape = super::record::shape(map.keys().map(std::ops::Deref::deref));
            let record = shape.record(map.into_values().map(Self::freeze));
            return Dynamic::from(Self(Arc::new(Node::Record(record))));
        }
        if value.is_array() {
            let items = value.cast::<Array>();
            let node = if !items.is_empty() && items.iter().all(Dynamic::is_float) {
                Node::Floats(items.iter().filter_map(|v| v.as_float().ok()).collect())
            } else {
                Node::List(items.into_iter().map(Self::freeze).collect())
            };
            return Dynamic::from(Self(Arc::new(node)));
        }
        value
    }
}

/// `a + b` with tables: maps merged (later keys win), lists joined, as `+`
/// does for maps and arrays.
fn plus(a: &Dynamic, b: &Dynamic) -> Result<Dynamic, Box<EvalAltResult>> {
    if let (Some(mut x), Some(y)) = (as_map(a), as_map(b)) {
        x.extend(y);
        return Ok(x.into());
    }
    if let (Some(mut x), Some(y)) = (as_array(a), as_array(b)) {
        x.extend(y);
        return Ok(x.into());
    }
    Err(format!("cannot add {} and {}", a.type_name(), b.type_name()).into())
}

/// A map or a map table as a Rhai map (one level; inner tables stay tables).
pub fn as_map(value: &Dynamic) -> Option<rhai::Map> {
    if let Some(table) = value.read_lock::<Table>() {
        return match &*table.0 {
            Node::Record(record) => Some(record.to_map()),
            _ => None,
        };
    }
    value.read_lock::<rhai::Map>().map(|m| m.clone())
}

/// An array or a list table as a Rhai array (one level).
pub fn as_array(value: &Dynamic) -> Option<Array> {
    if let Some(table) = value.read_lock::<Table>() {
        return match &*table.0 {
            Node::Record(_) => None,
            _ => Some(table.values()),
        };
    }
    value.read_lock::<Array>().map(|a| a.clone())
}

/// `value` with every table turned into Rhai arrays and maps (for converters
/// that do not know the table type, such as serde).
pub fn plain(value: &Dynamic) -> Dynamic {
    if let Some(table) = value.read_lock::<Table>() {
        return match &*table.0 {
            Node::Record(record) => Dynamic::from_map(
                (record.iter())
                    .map(|(k, v)| (k.as_str().into(), plain(v)))
                    .collect(),
            ),
            _ => Dynamic::from_array(table.values().iter().map(plain).collect()),
        };
    }
    if let Some(array) = value.read_lock::<Array>() {
        return Dynamic::from_array(array.iter().map(plain).collect());
    }
    if let Some(map) = value.read_lock::<rhai::Map>() {
        return Dynamic::from_map(map.iter().map(|(k, v)| (k.clone(), plain(v))).collect());
    }
    value.clone()
}

/// The table type and its functions for scripts. Tables cannot be changed;
/// `to_map` / `to_array` give a changeable copy (one level), `+` a new map or
/// array. `is_map` / `is_array` test either form; text is the JSON.
pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_type_with_name::<Table>("table")
        .register_iterator::<Table>()
        .register_indexer_get(
            |t: &mut Table, i: INT| -> Result<Dynamic, Box<EvalAltResult>> {
                let len = INT::try_from(t.len()).unwrap_or(INT::MAX);
                t.at(i).ok_or_else(|| {
                    EvalAltResult::ErrorArrayBounds(t.len(), i.min(len), Position::NONE).into()
                })
            },
        )
        .register_indexer_get(|t: &mut Table, key: ImmutableString| t.get(&key))
        // Taken by value (a reference count): Rhai treats them as pure and
        // writes nothing back, so they work on constants.
        .register_fn("len", |t: Table| INT::try_from(t.len()).unwrap_or(INT::MAX))
        .register_fn("is_empty", |t: Table| t.is_empty())
        .register_fn("keys", |t: Table| t.keys())
        .register_fn("values", |t: Table| t.values())
        .register_fn("contains", |t: Table, x: Dynamic| t.contains(&x));
    register_closures(engine);
    super::path::register(engine);
    register_conversions(engine);
    register_comparison(engine);
}

/// Same JSON content: a table equals a table, map or array with that content.
fn same(a: &Dynamic, b: &Dynamic) -> bool {
    // A table is never `()`, `true` or a number: no need to convert it.
    let scalar =
        |v: &Dynamic| v.is_unit() || v.is_bool() || v.is_int() || v.is_float() || v.is_string();
    if scalar(a) || scalar(b) {
        return false;
    }
    match (crate::convert::json(a), crate::convert::json(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn to_json(value: &Dynamic) -> Out<ImmutableString> {
    let json = crate::convert::json(value).map_err(|e| format!("to_json: {e}"))?;
    Ok(json.to_string().into())
}

/// `==` / `!=` by content with tables on either side, and `to_json` for
/// tables and for maps and arrays that hold tables (compact JSON text).
fn register_comparison(engine: &mut rhai::Engine) {
    engine
        .register_fn("==", |a: Table, b: Dynamic| same(&Dynamic::from(a), &b))
        .register_fn("==", |a: Dynamic, b: Table| same(&a, &Dynamic::from(b)))
        .register_fn("!=", |a: Table, b: Dynamic| !same(&Dynamic::from(a), &b))
        .register_fn("!=", |a: Dynamic, b: Table| !same(&a, &Dynamic::from(b)))
        .register_fn("to_json", |t: Table| to_json(&Dynamic::from(t)))
        .register_fn("to_json", |a: Array| to_json(&Dynamic::from_array(a)))
        .register_fn("to_json", |m: rhai::Map| to_json(&Dynamic::from_map(m)));
}

type Out<T> = Result<T, Box<EvalAltResult>>;

/// Calls `f` with `value` and expects a boolean.
fn test(ctx: &NativeCallContext, f: &FnPtr, value: Dynamic) -> Out<bool> {
    f.call_within_context::<bool>(ctx, (value,))
}

/// True when `f` holds for some value (`want`) or for every value (`!want`).
fn any(ctx: &NativeCallContext, t: &Table, f: &FnPtr, want: bool) -> Out<bool> {
    for v in t.values() {
        if test(ctx, f, v)? == want {
            return Ok(want);
        }
    }
    Ok(!want)
}

/// `some`, `all`, `filter` and `map` on tables, as on arrays: the
/// function sees each value (of a map: each value, in key order).
fn register_closures(engine: &mut rhai::Engine) {
    engine
        .register_fn("some", |ctx: NativeCallContext, t: Table, f: FnPtr| {
            any(&ctx, &t, &f, true)
        })
        .register_fn("all", |ctx: NativeCallContext, t: Table, f: FnPtr| {
            any(&ctx, &t, &f, false)
        })
        .register_fn(
            "filter",
            |ctx: NativeCallContext, t: Table, f: FnPtr| -> Out<Array> {
                let mut kept = Array::new();
                for v in t.values() {
                    if test(&ctx, &f, v.clone())? {
                        kept.push(v);
                    }
                }
                Ok(kept)
            },
        )
        .register_fn(
            "map",
            |ctx: NativeCallContext, t: Table, f: FnPtr| -> Out<Array> {
                let values = t.values().into_iter();
                values
                    .map(|v| f.call_within_context::<Dynamic>(&ctx, (v,)))
                    .collect()
            },
        );
}

/// True for a map table (`map`) or a list table (`!map`); nothing is copied.
fn table_is(value: &Dynamic, map: bool) -> bool {
    (value.read_lock::<Table>()).is_some_and(|t| matches!(&*t.0, Node::Record(_)) == map)
}

/// Tests, copies, text and `+` across tables, maps and arrays.
fn register_conversions(engine: &mut rhai::Engine) {
    engine
        // Maps and arrays in either form: `type_of` of a table is "table".
        .register_fn("is_map", |v: Dynamic| v.is_map() || table_is(&v, true))
        .register_fn("is_array", |v: Dynamic| v.is_array() || table_is(&v, false))
        .register_fn("to_array", |t: Table| t.values())
        .register_fn(
            "to_map",
            |t: Table| -> Result<rhai::Map, Box<EvalAltResult>> {
                as_map(&Dynamic::from(t)).ok_or_else(|| "to_map: the table is a list".into())
            },
        )
        .register_fn("to_array", |a: Array| a)
        .register_fn("to_map", |m: rhai::Map| m)
        .register_fn("to_string", |t: Table| t.to_json().to_string())
        .register_fn("to_debug", |t: Table| t.to_json().to_string())
        .register_fn("+", |a: Table, b: Table| {
            plus(&Dynamic::from(a), &Dynamic::from(b))
        })
        .register_fn("+", |a: Dynamic, b: Table| plus(&a, &Dynamic::from(b)))
        .register_fn("+", |a: Table, b: Dynamic| plus(&Dynamic::from(a), &b))
        .register_fn("+=", |a: &mut rhai::Map, b: Table| {
            a.extend(as_map(&Dynamic::from(b)).unwrap_or_default());
        })
        .register_fn("+=", |a: &mut Array, b: Table| {
            a.extend(as_array(&Dynamic::from(b)).unwrap_or_default());
        });
}
