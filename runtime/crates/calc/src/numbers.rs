//! Numbers as a spreadsheet has them, on Rhai's integers and floats:
//! integers stay integers while results are whole and fit, `/` always gives
//! a float, mixing both works. A result that is no finite number is an error
//! (a spreadsheet's #DIV/0! and #NUM!), unless the set's mode says otherwise
//! (`mode.rs`): the operator helpers also take the mode's flags.

use std::cmp::Ordering;

use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, INT};

use crate::mode::{DIVIDE_NAN, DIVIDE_ZERO, LOOSE, NAN};
use crate::runtime::{Out, fail, kind};

#[derive(Clone, Copy)]
pub enum Num {
    Int(INT),
    Float(FLOAT),
}

impl Num {
    pub fn get(x: &Dynamic) -> Option<Self> {
        x.as_int()
            .map(Self::Int)
            .or_else(|_| x.as_float().map(Self::Float))
            .ok()
    }

    pub fn of(x: &Dynamic, what: &str) -> Result<Self, Box<EvalAltResult>> {
        Self::read(x, what, 0)
    }

    /// As `of`; with `NAN` blank is NaN, with `LOOSE` any value is read
    /// with `to_num`.
    fn read(x: &Dynamic, what: &str, flags: INT) -> Result<Self, Box<EvalAltResult>> {
        if let Some(n) = Self::get(x) {
            return Ok(n);
        }
        if flags & NAN != 0 && x.is_unit() {
            return Ok(Self::Float(FLOAT::NAN));
        }
        if flags & LOOSE != 0 {
            return Ok(Self::Float(decyra_values::loose::num(x)));
        }
        fail(&format!("{what} needs numbers, got {}", kind(x)))
    }

    #[allow(clippy::cast_precision_loss)]
    pub fn float(self) -> FLOAT {
        match self {
            Self::Int(i) => i as FLOAT,
            Self::Float(f) => f,
        }
    }

    fn dynamic(self) -> Dynamic {
        match self {
            Self::Int(i) => Dynamic::from_int(i),
            Self::Float(f) => Dynamic::from_float(f),
        }
    }
}

/// Exact for two integers, else as floats; `None` when one is NaN.
pub fn compare(a: Num, b: Num) -> Option<Ordering> {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) => Some(x.cmp(&y)),
        _ => a.float().partial_cmp(&b.float()),
    }
}

type Int2 = fn(INT, INT) -> Option<INT>;
type Float2 = fn(FLOAT, FLOAT) -> FLOAT;

/// `formula_<name>(a, b)` and `formula_<name>(a, b, flags)`.
fn binary(engine: &mut Engine, name: &str, what: &'static str, int: Int2, float: Float2) {
    engine
        .register_fn(name, move |a: Dynamic, b: Dynamic| {
            arith(&a, &b, what, int, float, 0)
        })
        .register_fn(name, move |a: Dynamic, b: Dynamic, flags: INT| {
            arith(&a, &b, what, int, float, flags)
        });
}

pub fn register(engine: &mut Engine) {
    binary(engine, "formula_add", "`+`", INT::checked_add, |x, y| x + y);
    binary(engine, "formula_sub", "`-`", INT::checked_sub, |x, y| x - y);
    binary(engine, "formula_mul", "`*`", INT::checked_mul, |x, y| x * y);
    let pow: Int2 = |x, y| x.checked_pow(u32::try_from(y).ok()?);
    binary(engine, "formula_pow", "`^`", pow, FLOAT::powf);
    engine
        .register_fn("formula_div", |a: Dynamic, b: Dynamic| divide(&a, &b, 0))
        .register_fn("formula_div", |a: Dynamic, b: Dynamic, flags: INT| {
            divide(&a, &b, flags)
        })
        .register_fn("formula_neg", |x: Dynamic| negate(&x, 0))
        .register_fn("formula_neg", |x: Dynamic, flags: INT| negate(&x, flags))
        .register_fn("formula_abs", |x: Dynamic| {
            unary(&x, "ABS", INT::checked_abs, FLOAT::abs)
        })
        .register_fn("formula_min", |xs: Array| {
            extreme(&xs, "MIN", Ordering::Less)
        })
        .register_fn("formula_max", |xs: Array| {
            extreme(&xs, "MAX", Ordering::Greater)
        })
        .register_fn("formula_round", |x: Dynamic, digits: Dynamic| {
            round(&x, &digits)
        });
}

fn finite(x: FLOAT, what: &str, flags: INT) -> Out {
    if x.is_finite() || flags & NAN != 0 {
        Ok(Dynamic::from_float(x))
    } else {
        fail(&format!("{what} gives no finite number"))
    }
}

/// Integer arithmetic while it fits, float arithmetic otherwise.
fn arith(a: &Dynamic, b: &Dynamic, what: &str, int: Int2, float: Float2, flags: INT) -> Out {
    let (a, b) = (Num::read(a, what, flags)?, Num::read(b, what, flags)?);
    if let (Num::Int(x), Num::Int(y)) = (a, b)
        && let Some(v) = int(x, y)
    {
        return Ok(Dynamic::from_int(v));
    }
    finite(float(a.float(), b.float()), what, flags)
}

fn negate(x: &Dynamic, flags: INT) -> Out {
    let n = Num::read(x, "`-`", flags)?;
    if let Num::Int(i) = n
        && let Some(v) = i.checked_neg()
    {
        return Ok(Dynamic::from_int(v));
    }
    finite(-n.float(), "`-`", flags)
}

fn unary(x: &Dynamic, what: &str, int: fn(INT) -> Option<INT>, float: fn(FLOAT) -> FLOAT) -> Out {
    let x = Num::of(x, what)?;
    if let Num::Int(i) = x
        && let Some(v) = int(i)
    {
        return Ok(Dynamic::from_int(v));
    }
    finite(float(x.float()), what, 0)
}

/// Never integer division: `7 / 2` is 3.5. A zero divisor is an error, NaN
/// or 0 as the flags say.
fn divide(a: &Dynamic, b: &Dynamic, flags: INT) -> Out {
    let what = "`/`";
    let (x, y) = (
        Num::read(a, what, flags)?.float(),
        Num::read(b, what, flags)?.float(),
    );
    if y == 0.0 {
        return match flags & (DIVIDE_NAN | DIVIDE_ZERO) {
            DIVIDE_NAN => Ok(Dynamic::from_float(FLOAT::NAN)),
            DIVIDE_ZERO => Ok(Dynamic::from_float(0.0)),
            _ => fail("`/` divides by zero"),
        };
    }
    finite(x / y, what, flags)
}

/// The smallest (`Less`) or largest (`Greater`) number, as it was given.
fn extreme(xs: &Array, what: &str, wanted: Ordering) -> Out {
    if let Some(column) = crate::matrices::column_extreme(xs, wanted == Ordering::Greater) {
        return column;
    }
    let mut best: Option<Num> = None;
    for x in xs {
        let n = Num::of(x, what)?;
        if best.is_none_or(|b| compare(n, b) == Some(wanted)) {
            best = Some(n);
        }
    }
    Ok(best.map_or(Dynamic::UNIT, Num::dynamic))
}

/// Half away from zero to `digits` decimals (negative: tens, hundreds …),
/// on the decimal value a spreadsheet shows: `ROUND(2.675, 2)` is 2.68 even
/// though the float is 2.67499999…. Integers stay integers.
fn round(x: &Dynamic, digits: &Dynamic) -> Out {
    #[allow(clippy::cast_possible_truncation)]
    let digits = match Num::of(digits, "ROUND")? {
        Num::Int(d) => d,
        Num::Float(d) => d.trunc() as INT,
    }
    .clamp(-400, 400);
    Ok(match Num::of(x, "ROUND")? {
        Num::Int(i) => match decimal(i128::from(i), 0, digits) {
            None => Dynamic::from_int(i),
            Some((m, scale)) => whole(m, scale),
        },
        Num::Float(f) => Dynamic::from_float(round_float(f, digits)),
    })
}

use crate::arithmetic::{decimal, round_float};

/// `m · 10^scale` (scale ≥ 0) as an integer when it fits, else a float.
fn whole(m: i128, scale: INT) -> Dynamic {
    let value = u32::try_from(scale)
        .ok()
        .and_then(|s| 10_i128.checked_pow(s))
        .and_then(|p| m.checked_mul(p))
        .and_then(|v| INT::try_from(v).ok());
    value.map_or_else(
        || Dynamic::from_float(format!("{m}e{scale}").parse().unwrap_or(FLOAT::NAN)),
        Dynamic::from_int,
    )
}
