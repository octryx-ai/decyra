use super::{Mode, ResultValue, V, finite, number, whole};
use crate::arithmetic::{decimal, round_float};
use decyra_values::native::Round;

pub(super) fn run(name: &str, args: &[V], _: Mode, _: usize) -> ResultValue {
    if name == "NAN" {
        return Ok(V::Float(f64::NAN));
    }
    let first = &args[0];
    let valid = matches!(first, V::Int(_)) || matches!(first,V::Float(x) if x.is_finite());
    match name {
        "ISNAN" => Ok(V::Bool(matches!(first,V::Float(x) if x.is_nan()))),
        "ISFINITE" => Ok(V::Bool(valid)),
        "NAN_TO_NUM" => Ok(if valid {
            first.clone()
        } else {
            args.get(1).cloned().unwrap_or(V::Int(0))
        }),
        "MIN" | "MAX" => extreme(name, args),
        "SUM" => sum(args),
        "CLAMP" => clamp(first, &args[1], &args[2]),
        "MOD" => modulo(first, &args[1]),
        "POWER" => Ok(V::Float(finite(number(first)?.powf(number(&args[1])?))?)),
        "ROUND" => round(first, args.get(1).unwrap_or(&V::Int(0))),
        "ROUND_EVEN" => even(first, args.get(1).unwrap_or(&V::Int(0))),
        _ => unary(name, first),
    }
}

fn unary(name: &str, value: &V) -> ResultValue {
    if let V::Int(n) = value {
        match name {
            "FLOOR" | "CEILING" | "TRUNC" => return Ok(value.clone()),
            "ABS" if *n != i64::MIN => return Ok(V::Int(n.abs())),
            _ => {}
        }
    }
    let x = number(value)?;
    Ok(V::Float(match name {
        "SIGN" => return Ok(V::Int(i64::from(x > 0.) - i64::from(x < 0.))),
        "ABS" => finite(x.abs())?,
        "FLOOR" => finite(x)?.floor(),
        "CEILING" => finite(x)?.ceil(),
        "TRUNC" => finite(x)?.trunc(),
        "EXP" => finite(x.exp())?,
        "SQRT" if x.is_nan() || x >= 0. => x.sqrt(),
        "LN" if x.is_nan() || x > 0. => x.ln(),
        "LOG10" if x.is_nan() || x > 0. => x.log10(),
        _ => return Err("outside function domain".into()),
    }))
}

fn clamp(value: &V, lo: &V, hi: &V) -> ResultValue {
    let (x, low, high) = (number(value)?, number(lo)?, number(hi)?);
    if low > high {
        return Err("low exceeds high".into());
    }
    Ok(if x < low {
        lo
    } else if x > high {
        hi
    } else {
        value
    }
    .clone())
}

fn sum(args: &[V]) -> ResultValue {
    let mut total = V::Int(0);
    for arg in args {
        let values = match arg {
            V::List(xs) => xs.as_ref(),
            v => std::slice::from_ref(v),
        };
        for value in values {
            if let (V::Int(a), V::Int(b)) = (&total, value)
                && let Some(n) = a.checked_add(*b)
            {
                total = V::Int(n);
            } else {
                total = V::Float(number(&total)? + number(value)?);
            }
        }
    }
    Ok(total)
}

fn extreme(name: &str, args: &[V]) -> ResultValue {
    if let [V::Matrix(m), V::Text(column)] = args {
        let index = m.column(column).ok_or("unknown matrix column")?;
        let mut cells = m.rows().map(|row| row[index].num());
        let first = cells.next().unwrap_or_default();
        return Ok(V::Float(cells.fold(first, |best, n| {
            if (name == "MIN" && n < best) || (name == "MAX" && n > best) {
                n
            } else {
                best
            }
        })));
    }
    let mut best = &args[0];
    number(best)?;
    for item in &args[1..] {
        let order = match (item, best) {
            (V::Int(x), V::Int(y)) => Some(x.cmp(y)),
            _ => number(item)?.partial_cmp(&number(best)?),
        };
        if order.is_some_and(|o| if name == "MAX" { o.is_gt() } else { o.is_lt() }) {
            best = item;
        }
    }
    Ok(best.clone())
}

fn modulo(left: &V, right: &V) -> ResultValue {
    if number(right)? == 0. {
        return Err("division by zero".into());
    }
    if let (V::Int(a), V::Int(b)) = (left, right) {
        let rem = a.checked_rem_euclid(*b).unwrap_or(0);
        return Ok(V::Int(if *b < 0 && rem != 0 { rem + b } else { rem }));
    }
    let (x, y) = (number(left)?, number(right)?);
    Ok(V::Float(finite(x - y * (x / y).floor())?))
}

#[allow(clippy::cast_possible_truncation)]
fn round(value: &V, places: &V) -> ResultValue {
    let digits = (number(places)?.trunc() as i64).clamp(-400, 400);
    if let V::Int(n) = value {
        let Some((m, scale)) = decimal(i128::from(*n), 0, digits) else {
            return Ok(value.clone());
        };
        let exact = u32::try_from(scale)
            .ok()
            .and_then(|s| 10_i128.checked_pow(s))
            .and_then(|p| m.checked_mul(p))
            .and_then(|i| i64::try_from(i).ok());
        return Ok(exact.map_or_else(
            || V::Float(format!("{m}e{scale}").parse().unwrap_or(f64::NAN)),
            V::Int,
        ));
    }
    Ok(V::Float(round_float(number(value)?, digits)))
}

fn even(value: &V, places: &V) -> ResultValue {
    let digits = whole(places)?.clamp(-300, 300);
    if digits >= 0 && matches!(value, V::Int(_)) {
        return Ok(value.clone());
    }
    let factor = 10_f64.powi(i32::try_from(digits).map_err(|e| e.to_string())?);
    let scaled = finite(number(value)? * factor)?;
    Ok(V::Float(finite(Round::HalfEven.apply(scaled) / factor)?))
}
