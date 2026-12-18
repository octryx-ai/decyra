//! `FLOOR`, `CEILING`, `TRUNC`, `MOD`, `POWER`, `SQRT`, `EXP`, LN, `LOG10`, `SIGN`, `CLAMP`.

use rhai::{Dynamic, Engine, FLOAT, INT};

use super::{Res, finite, number, whole};
use crate::numbers::Num;
use crate::runtime::fail;

/// `ROUND_EVEN(x, digits)`: IEEE half-to-even rounding; integers stay integers for `digits >= 0`.
fn round_even(x: Dynamic, digits: Dynamic) -> Res<Dynamic> {
    let d = whole(&digits, "ROUND_EVEN")?.clamp(-300, 300);
    match Num::of(&x, "ROUND_EVEN")? {
        Num::Int(i) if d >= 0 => Ok(Dynamic::from_int(i)),
        n => {
            let v = finite(n.float(), "ROUND_EVEN")?;
            let out = if d == 0 {
                decyra_values::loose::Round::HalfEven.apply(v)
            } else {
                #[allow(clippy::cast_possible_truncation)]
                let factor = 10.0_f64.powi(d as i32);
                let scaled = finite(v * factor, "ROUND_EVEN")?;
                finite(
                    decyra_values::loose::Round::HalfEven.apply(scaled) / factor,
                    "ROUND_EVEN",
                )?
            };
            Ok(Dynamic::from_float(out))
        }
    }
}

/// FLOOR, CEILING, TRUNC: integers stay integers.
fn rounding(x: &Dynamic, what: &str, f: fn(FLOAT) -> FLOAT) -> Res<Dynamic> {
    match Num::of(x, what)? {
        Num::Int(i) => Ok(Dynamic::from_int(i)),
        Num::Float(v) => Ok(Dynamic::from_float(f(finite(v, what)?))),
    }
}

fn modulo(x: Dynamic, y: Dynamic) -> Res<Dynamic> {
    match (Num::of(&x, "MOD")?, Num::of(&y, "MOD")?) {
        (_, Num::Int(0)) => fail("MOD: division by 0"),
        (Num::Int(a), Num::Int(b)) => {
            let rest = a.rem_euclid(b);
            Ok(Dynamic::from_int(if b < 0 && rest != 0 {
                rest + b
            } else {
                rest
            }))
        }
        (a, b) => {
            let (a, b) = (a.float(), b.float());
            if b == 0.0 {
                return fail("MOD: division by 0");
            }
            Ok(Dynamic::from_float(finite(a - b * (a / b).floor(), "MOD")?))
        }
    }
}

fn power(x: Dynamic, y: Dynamic) -> Res<FLOAT> {
    finite(number(&x, "POWER")?.powf(number(&y, "POWER")?), "POWER")
}

/// SQRT, LN, LOG10: defined from 0 on (`open`: above 0).
fn partial(x: &Dynamic, what: &str, open: bool, f: fn(FLOAT) -> FLOAT) -> Res<FLOAT> {
    let v = number(x, what)?;
    if v < 0.0 || (open && v == 0.0) {
        let need = if open {
            "a positive number"
        } else {
            "a number that is not negative"
        };
        return fail(&format!("{what} needs {need}"));
    }
    Ok(f(v))
}

fn sign(x: Dynamic) -> Res<INT> {
    let v = number(&x, "SIGN")?;
    Ok(if v > 0.0 {
        1
    } else if v < 0.0 {
        -1
    } else {
        0
    })
}

fn clamp(x: Dynamic, lo: Dynamic, hi: Dynamic) -> Res<Dynamic> {
    let value = Num::of(&x, "CLAMP")?;
    let (low, high) = (Num::of(&lo, "CLAMP")?, Num::of(&hi, "CLAMP")?);
    if low.float() > high.float() {
        return fail("CLAMP needs low <= high");
    }
    let pick = if value.float() < low.float() {
        low
    } else if value.float() > high.float() {
        high
    } else {
        value
    };
    Ok(match pick {
        Num::Int(i) => Dynamic::from_int(i),
        Num::Float(v) => Dynamic::from_float(v),
    })
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_floor", |x: Dynamic| {
            rounding(&x, "FLOOR", FLOAT::floor)
        })
        .register_fn("formula_ceiling", |x: Dynamic| {
            rounding(&x, "CEILING", FLOAT::ceil)
        })
        .register_fn("formula_trunc", |x: Dynamic| {
            rounding(&x, "TRUNC", FLOAT::trunc)
        })
        .register_fn("formula_round_even", round_even)
        .register_fn("formula_mod", modulo)
        .register_fn("formula_power", power)
        .register_fn("formula_sqrt", |x: Dynamic| {
            partial(&x, "SQRT", false, FLOAT::sqrt)
        })
        .register_fn("formula_exp", |x: Dynamic| {
            finite(number(&x, "EXP")?.exp(), "EXP")
        })
        .register_fn("formula_ln", |x: Dynamic| {
            partial(&x, "LN", true, FLOAT::ln)
        })
        .register_fn("formula_log10", |x: Dynamic| {
            partial(&x, "LOG10", true, FLOAT::log10)
        })
        .register_fn("formula_sign", sign)
        .register_fn("formula_clamp", clamp);
}
