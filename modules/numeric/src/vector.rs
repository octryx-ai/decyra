//! numpy's element-wise functions on whole arrays, so that a script handles
//! hundreds of values in one call instead of a loop. Arguments are arrays,
//! data table lists or numbers (a number applies to every element, as numpy
//! broadcasts a scalar); results are arrays of floats. Arrays of different
//! lengths are an error. Each element follows the scalar function of the
//! same name (`scalar.rs`).

use decyra_sdk::Table;
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

type Fallible<T> = Result<T, Box<EvalAltResult>>;
/// An element-wise function of two floats.
type Binary = fn(FLOAT, FLOAT) -> FLOAT;

pub fn register(engine: &mut rhai::Engine) {
    for (name, op) in BINARY {
        for_shapes2(engine, name, *op);
    }
    engine
        .register_fn("gather", |row: rhai::Map, names: Dynamic| {
            gather(&|k| row.get(k).cloned(), &names)
        })
        .register_fn("gather", |row: Table, names: Dynamic| {
            gather(&|k| Some(row.get(k)), &names)
        })
        .register_fn("to_map", |keys: Dynamic, values: Array| {
            to_map(&keys, &values)
        })
        .register_fn("take", |xs: Array, indices: Dynamic| take(&xs, &indices))
        .register_fn("scatter", |len: INT, indices: Dynamic, values: Array| {
            scatter(len, &indices, &values)
        })
        .register_fn("isinf", |xs: Array| {
            xs.iter()
                .map(|x| Dynamic::from_bool(number(x).is_infinite()))
                .collect::<Array>()
        })
        .register_fn("isnan", |xs: Array| {
            xs.iter()
                .map(|x| Dynamic::from_bool(number(x).is_nan()))
                .collect::<Array>()
        })
        .register_fn("where", |cond: Dynamic, a: Dynamic, b: Dynamic| {
            select(&cond, &a, &b)
        })
        .register_fn("f32", |xs: Array| map(&xs, crate::f32_of))
        .register_fn("log1p", |xs: Array| map(&xs, FLOAT::ln_1p))
        .register_fn("abs", |xs: Array| map(&xs, FLOAT::abs))
        .register_fn("sign", |xs: Array| map(&xs, crate::scalar::sign))
        .register_fn("maximum", |xs: Array, y: FLOAT| {
            map(&xs, |x| crate::scalar::maximum(x, y))
        })
        .register_fn("clip", |xs: Array, lo: FLOAT, hi: FLOAT| {
            map(&xs, |x| crate::scalar::clip(x, lo, hi))
        });
}

const BINARY: &[(&str, Binary)] = &[
    ("add", |a, b| a + b),
    ("subtract", |a, b| a - b),
    ("multiply", |a, b| a * b),
    ("divide", |a, b| a / b),
];

/// A binary function for every combination of array, table and number with
/// at least one array or table.
fn for_shapes2(engine: &mut rhai::Engine, name: &str, op: Binary) {
    engine
        .register_fn(name, move |a: Array, b: Array| {
            zip(&floats(&a), &floats(&b), op)
        })
        .register_fn(name, move |a: Array, b: Table| {
            zip(&floats(&a), &table(&b), op)
        })
        .register_fn(name, move |a: Table, b: Array| {
            zip(&table(&a), &floats(&b), op)
        })
        .register_fn(name, move |a: Array, b: FLOAT| map(&a, |x| op(x, b)))
        .register_fn(name, move |a: FLOAT, b: Array| map(&b, |x| op(a, x)));
}

fn zip(a: &[FLOAT], b: &[FLOAT], op: Binary) -> Fallible<Array> {
    if a.len() != b.len() {
        return Err(format!("arrays of {} and {} values", a.len(), b.len()).into());
    }
    Ok(a.iter()
        .zip(b)
        .map(|(&x, &y)| Dynamic::from_float(op(x, y)))
        .collect())
}

fn map(xs: &Array, f: impl Fn(FLOAT) -> FLOAT) -> Array {
    xs.iter()
        .map(|x| Dynamic::from_float(f(number(x))))
        .collect()
}

/// `np.where`: `a` where `cond` (an array or table list of booleans) is
/// true, else `b` (arrays, tables or numbers).
fn select(cond: &Dynamic, a: &Dynamic, b: &Dynamic) -> Fallible<Array> {
    let cond = if let Some(t) = cond.read_lock::<Table>() {
        t.values()
    } else {
        cond.clone()
            .into_array()
            .map_err(|t| format!("where: the condition must be a list, not {t}"))?
    };
    let (a, b) = (operand(a, cond.len())?, operand(b, cond.len())?);
    Ok(cond
        .iter()
        .enumerate()
        .map(|(i, c)| {
            Dynamic::from_float(if c.as_bool().unwrap_or(false) {
                a[i]
            } else {
                b[i]
            })
        })
        .collect())
}

/// An array, table or number as `len` floats.
fn operand(x: &Dynamic, len: usize) -> Fallible<Vec<FLOAT>> {
    let values = if let Some(t) = x.read_lock::<Table>() {
        table(&t)
    } else if let Some(a) = x.read_lock::<Array>() {
        floats(&a)
    } else {
        vec![number(x); len]
    };
    if values.len() == len {
        Ok(values)
    } else {
        Err(format!("{} values where {len} are needed", values.len()).into())
    }
}

/// Values of a row (map) by name, as floats: numbers as they are, text
/// parsed as Python's `float()` does ("nan" / "inf" included; invalid text is
/// an error), booleans as 1 / 0; missing names and `()` are NaN.
fn gather(row: &dyn Fn(&str) -> Option<Dynamic>, names: &Dynamic) -> Fallible<Array> {
    let names = if let Some(t) = names.read_lock::<Table>() {
        t.values()
    } else {
        names
            .clone()
            .into_array()
            .map_err(|t| format!("gather: names must be a list, not {t}"))?
    };
    names
        .iter()
        .map(|n| {
            let value = n
                .read_lock::<rhai::ImmutableString>()
                .and_then(|k| row(k.as_str()));
            value
                .map_or(Ok(FLOAT::NAN), |v| float_of(&v))
                .map(Dynamic::from_float)
        })
        .collect()
}

#[allow(clippy::cast_precision_loss)]
fn float_of(v: &Dynamic) -> Fallible<FLOAT> {
    if let Some(text) = v.read_lock::<rhai::ImmutableString>() {
        return text
            .trim()
            .parse::<FLOAT>()
            .map_err(|_| format!("gather: '{}' is not a number", text.as_str()).into());
    }
    if let Ok(b) = v.as_bool() {
        return Ok(if b { 1.0 } else { 0.0 });
    }
    Ok(number(v))
}

/// A map of `keys` (names) to `values`, the reverse of `gather`.
fn to_map(keys: &Dynamic, values: &Array) -> Fallible<rhai::Map> {
    let keys = if let Some(t) = keys.read_lock::<Table>() {
        t.values()
    } else {
        keys.clone()
            .into_array()
            .map_err(|t| format!("to_map: keys must be a list, not {t}"))?
    };
    if keys.len() != values.len() {
        return Err(format!("to_map: {} keys and {} values", keys.len(), values.len()).into());
    }
    Ok(keys
        .iter()
        .zip(values)
        .map(|(k, v)| (k.to_string().into(), v.clone()))
        .collect())
}

/// `np.take`: the elements at `indices` (a list of integers).
fn take(xs: &Array, indices: &Dynamic) -> Fallible<Array> {
    indexes(indices)?
        .into_iter()
        .map(|i| {
            xs.get(i)
                .cloned()
                .ok_or_else(|| format!("take: index {i} out of bounds for {}", xs.len()).into())
        })
        .collect()
}

/// A new array of `len` zeros with `values` at `indices` (numpy's `put`).
fn scatter(len: INT, indices: &Dynamic, values: &Array) -> Fallible<Array> {
    let len = usize::try_from(len).map_err(|_| "scatter: negative length")?;
    let indices = indexes(indices)?;
    if indices.len() != values.len() {
        return Err(format!(
            "scatter: {} indices and {} values",
            indices.len(),
            values.len()
        )
        .into());
    }
    let mut out = vec![Dynamic::from_float(0.0); len];
    for (i, v) in indices.into_iter().zip(values) {
        *out.get_mut(i)
            .ok_or_else(|| format!("scatter: index {i} out of bounds for {len}"))? = v.clone();
    }
    Ok(out)
}

fn indexes(list: &Dynamic) -> Fallible<Vec<usize>> {
    let items = if let Some(t) = list.read_lock::<Table>() {
        t.values()
    } else {
        list.clone()
            .into_array()
            .map_err(|t| format!("expected a list of indices, not {t}"))?
    };
    items
        .iter()
        .map(|i| {
            i.as_int()
                .ok()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(|| "expected non-negative integer indices".into())
        })
        .collect()
}

fn table(t: &Table) -> Vec<FLOAT> {
    t.floats()
        .map_or_else(|| floats(&t.values()), <[FLOAT]>::to_vec)
}

fn floats(xs: &Array) -> Vec<FLOAT> {
    xs.iter().map(number).collect()
}

#[allow(clippy::cast_precision_loss)]
fn number(x: &Dynamic) -> FLOAT {
    x.as_float()
        .or_else(|_| x.as_int().map(|i| i as FLOAT))
        .unwrap_or(FLOAT::NAN)
}
