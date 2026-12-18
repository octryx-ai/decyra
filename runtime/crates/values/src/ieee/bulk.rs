//! Python's number texts over whole maps at once, for feature vectors with
//! hundreds of values (a loop in a script costs about ten times as much):
//! `py_sig(x, n)` is Python's `float(f'{x:.{n}g}')`, `py_sig_all(values, n)`
//! applies it to every number of a map or table, `nan_to_unit(values)` turns
//! NaN into `()`, `py_str_all(values, bools)` writes booleans as given.

use rhai::{Dynamic, Engine, EvalAltResult, FLOAT, INT, ImmutableString, Map};

use super::python::{format, text};
use crate::table::entries;

type Result<T> = std::result::Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut Engine) {
    engine
        .register_fn("py_sig", |x: FLOAT, digits: INT| sig(x, digits))
        .register_fn("py_sig", |x: INT, digits: INT| {
            #[allow(clippy::cast_precision_loss)]
            sig(x as FLOAT, digits)
        })
        .register_fn("py_sig_all", |values: Dynamic, digits: INT| {
            sig_all(&values, digits)
        })
        .register_fn("nan_to_unit", |values: Dynamic| nan_to_unit(&values))
        .register_fn("py_str_all", |values: Dynamic, bools: rhai::Array| {
            texts(&values, &bools)
        });
}

/// `float(f'{x:.{digits}g}')`: `x` rounded to `digits` significant digits
/// on its exact binary value, halves to even, read back as a float.
fn sig(x: FLOAT, digits: INT) -> Result<FLOAT> {
    let spec = format!(".{}g", digits.clamp(0, 999));
    let rounded = format(x, &spec)?;
    rounded
        .parse::<FLOAT>()
        .map_err(|_| format!("py_sig: no number in '{rounded}'").into())
}

/// Every number rounded by `py_sig` (an int as the float nearest to it);
/// booleans as they are; NaN, text, `()`, lists and maps left out.
fn sig_all(values: &Dynamic, digits: INT) -> Result<Map> {
    let mut out = Map::new();
    for (k, v) in fields(values, "py_sig_all")? {
        #[allow(clippy::cast_precision_loss)]
        let number = v
            .as_float()
            .ok()
            .or_else(|| v.as_int().ok().map(|i| i as FLOAT));
        if let Some(x) = number {
            if !x.is_nan() {
                out.insert(k.as_str().into(), Dynamic::from_float(sig(x, digits)?));
            }
        } else if v.is_bool() {
            out.insert(k.as_str().into(), v);
        }
    }
    Ok(out)
}

/// The same map with every NaN float as `()` (JSON has no NaN).
fn nan_to_unit(values: &Dynamic) -> Result<Map> {
    let fields = fields(values, "nan_to_unit")?;
    let nan = |v: &Dynamic| v.as_float().is_ok_and(FLOAT::is_nan);
    Ok(fields
        .into_iter()
        .map(|(k, v)| (k.as_str().into(), if nan(&v) { Dynamic::UNIT } else { v }))
        .collect())
}

/// `py_str_all` with booleans written as `bools[0]` (false) and `bools[1]`
/// (true), e.g. `["false", "true"]` for a rule engine reading JSON texts.
fn texts(values: &Dynamic, bools: &[Dynamic]) -> Result<Map> {
    let word = |i: usize| -> Result<Dynamic> {
        bools
            .get(i)
            .filter(|b| b.is_string())
            .cloned()
            .ok_or_else(|| "py_str_all: bools must be [false text, true text]".into())
    };
    let (no, yes) = (word(0)?, word(1)?);
    let mut out = Map::new();
    for (k, v) in fields(values, "py_str_all")? {
        let t = match v.as_bool() {
            Ok(b) => {
                if b {
                    yes.clone()
                } else {
                    no.clone()
                }
            }
            Err(_) if v.is_unit() => Dynamic::UNIT,
            Err(_) => text(&v)?.into(),
        };
        out.insert(k.as_str().into(), t);
    }
    Ok(out)
}

fn fields(values: &Dynamic, name: &str) -> Result<Vec<(ImmutableString, Dynamic)>> {
    entries(values)
        .ok_or_else(|| format!("{name} takes a map or table, not {}", values.type_name()).into())
}
