//! Integer keys of categorical parts for lookup tables: each part is a code
//! `int(v + 1)` (truncated) of a finite value, 0 for a missing (non-finite)
//! one, and must lie in `[0, radix)`; the key is the parts in base `radix`.
//! A part outside the range is an error, also when the key is not used
//! afterwards (callers rely on the failure).

use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

type Fallible<T> = Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_fn("category_key", |parts: Array, radix: INT| {
            key(&parts, radix)
        })
        .register_fn("category_key", |parts: Array, radix: INT, valid: bool| {
            key(&parts, radix).map(|k| if valid { k } else { -1 })
        })
        .register_fn("category_code", |x: Dynamic, radix: INT| {
            let v = number(&x);
            code(v, radix).map(|c| if v.is_finite() { c } else { -1 })
        })
        .register_fn("bucket", |x: Dynamic, edges: Dynamic| {
            bucket(number(&x), &edges)
        });
}

fn key(parts: &Array, radix: INT) -> Fallible<INT> {
    parts.iter().try_fold(0, |acc: INT, p| {
        let c = code(number(p), radix)?;
        acc.checked_mul(radix)
            .and_then(|k| k.checked_add(c))
            .ok_or_else(|| "category_key: the key does not fit 64 bits".into())
    })
}

#[allow(clippy::cast_possible_truncation)]
fn code(v: FLOAT, radix: INT) -> Fallible<INT> {
    let c = if v.is_finite() {
        (v + 1.0).trunc()
    } else {
        0.0
    };
    if c >= 0.0 && c < radix as FLOAT {
        Ok(c as INT)
    } else {
        Err("key part out of range".into())
    }
}

/// `searchsorted(edges, x, "left")` as a float; NaN for a non-finite `x`.
#[allow(clippy::cast_precision_loss)]
fn bucket(x: FLOAT, edges: &Dynamic) -> Fallible<FLOAT> {
    if !x.is_finite() {
        return Ok(FLOAT::NAN);
    }
    let values = crate::floats_of(edges)?;
    Ok(crate::search(&values, x, false) as FLOAT)
}

#[allow(clippy::cast_precision_loss)]
fn number(x: &Dynamic) -> FLOAT {
    x.as_float()
        .or_else(|_| x.as_int().map(|i| i as FLOAT))
        .unwrap_or(FLOAT::NAN)
}
