//! Checked integer operations promote to floating point on overflow.
use super::{Fault, Mode, Op, V};
use crate::mode::{Divide, Numbers};
use std::cmp::Ordering;

pub fn truth(v: &V, mode: Mode) -> Result<bool, String> {
    match v {
        V::Bool(b) => Ok(*b),
        _ if mode.loose() => Ok(v.truth()),
        _ => Err("expected TRUE or FALSE".into()),
    }
}

fn numeric(v: &V, mode: Mode) -> Result<f64, String> {
    match v {
        V::Int(_) | V::Float(_) => Ok(v.num()),
        V::Blank if mode.numbers == Numbers::Nan => Ok(f64::NAN),
        _ if mode.loose() => Ok(v.num()),
        _ => Err("expected a number".into()),
    }
}

fn finite(x: f64, mode: Mode) -> Result<V, String> {
    if x.is_finite() || mode.numbers == Numbers::Nan {
        Ok(V::Float(x))
    } else {
        Err("non-finite arithmetic result".into())
    }
}

pub fn negate(v: &V, mode: Mode) -> Result<V, String> {
    if let V::Int(i) = v
        && let Some(n) = i.checked_neg()
    {
        return Ok(V::Int(n));
    }
    finite(-numeric(v, mode)?, mode)
}

pub(super) fn text(v: &V) -> Result<String, String> {
    match v {
        V::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.into()),
        V::Text(s) => Ok(s.to_string()),
        V::Int(x) => Ok(x.to_string()),
        V::Float(x) => Ok(x.to_string()),
        _ => Err("expected text, number or boolean".into()),
    }
}

pub fn binary(op: Op, a: &V, b: &V, mode: Mode, limit: usize) -> Result<V, Fault> {
    if op == Op::Concat {
        return concat(a, b, limit);
    }
    if matches!(op, Op::Eq | Op::Ne | Op::Lt | Op::Gt | Op::Le | Op::Ge) {
        return Ok(V::Bool(compare(op, a, b, mode)?));
    }
    if let (V::Int(x), V::Int(y)) = (a, b) {
        let result = match op {
            Op::Add => x.checked_add(*y),
            Op::Sub => x.checked_sub(*y),
            Op::Mul => x.checked_mul(*y),
            Op::Pow => u32::try_from(*y).ok().and_then(|p| x.checked_pow(p)),
            _ => None,
        };
        if let Some(n) = result {
            return Ok(V::Int(n));
        }
    }
    let (x, y) = (numeric(a, mode)?, numeric(b, mode)?);
    let value = match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        Op::Mul => x * y,
        Op::Pow => x.powf(y),
        Op::Div if y == 0. => {
            return match mode.divide {
                Divide::Error => Err("division by zero".into()),
                Divide::Zero => Ok(V::Float(0.)),
                Divide::Nan => Ok(V::Float(f64::NAN)),
            };
        }
        Op::Div => x / y,
        _ => return Err("invalid arithmetic instruction".into()),
    };
    finite(value, mode).map_err(Into::into)
}

fn compare(op: Op, a: &V, b: &V, mode: Mode) -> Result<bool, String> {
    let equality = matches!(op, Op::Eq | Op::Ne);
    let numbers = matches!(a, V::Int(_) | V::Float(_)) && matches!(b, V::Int(_) | V::Float(_));
    if mode.loose() && !numbers {
        return Ok(match op {
            Op::Eq => a.loose_eq(b),
            Op::Ne => !a.loose_eq(b),
            Op::Lt => a.loose_lt(b),
            Op::Gt => b.loose_lt(a),
            Op::Le => !b.loose_lt(a),
            _ => !a.loose_lt(b),
        });
    }
    let order = match (a, b) {
        (V::Int(x), V::Int(y)) => Some(x.cmp(y)),
        _ if numbers => a.num().partial_cmp(&b.num()),
        (V::Text(x), V::Text(y)) => Some(x.cmp(y)),
        (V::Bool(x), V::Bool(y)) if equality => Some(x.cmp(y)),
        (V::Blank, _) | (_, V::Blank) if equality => {
            return Ok((op == Op::Eq) == matches!((a, b), (V::Blank, V::Blank)));
        }
        _ => return Err("incompatible comparison".into()),
    };
    Ok(match op {
        Op::Eq => order == Some(Ordering::Equal),
        Op::Ne => order != Some(Ordering::Equal),
        Op::Lt => order.is_some_and(Ordering::is_lt),
        Op::Gt => order.is_some_and(Ordering::is_gt),
        Op::Le => order.is_some_and(Ordering::is_le),
        _ => order.is_some_and(Ordering::is_ge),
    })
}

fn concat(a: &V, b: &V, limit: usize) -> Result<V, Fault> {
    let mut out = text(a)?;
    let suffix = text(b)?;
    if out.len().saturating_add(suffix.len()) > limit {
        return Err(Fault::Limit("text"));
    }
    out.push_str(&suffix);
    Ok(V::Text(out.into()))
}
