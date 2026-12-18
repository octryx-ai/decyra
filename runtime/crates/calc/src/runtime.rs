//! The functions translated formulas call, prefixed `formula_` so they never
//! clash with script functions. They check the run-time types and name the
//! operator or function in every error.

use std::cmp::Ordering;

use rhai::{Array, Dynamic, Engine, EvalAltResult, INT, ImmutableString};

use crate::mode::LOOSE;
use crate::numbers::{self, Num};

pub type Out = Result<Dynamic, Box<EvalAltResult>>;

pub fn fail<T>(message: &str) -> Result<T, Box<EvalAltResult>> {
    Err(format!("formula: {message}").into())
}

/// What a value is, in the words of the formula language.
pub fn kind(x: &Dynamic) -> &'static str {
    if x.is_int() || x.is_float() {
        "number"
    } else if x.is_string() {
        "text"
    } else if x.is_bool() {
        "boolean"
    } else if x.is_unit() {
        "blank"
    } else {
        "a list or record"
    }
}

/// The functions the translated programs call (`formula_*` and the value
/// helpers of the formula language), registered on `engine`.
pub fn register(engine: &mut Engine) {
    {
        numbers::register(engine);
        crate::coverage::register(engine);
        register_compare(engine);
        crate::values::register(engine);
        crate::matrices::register(engine);
        crate::typed::register(engine);
        crate::packs::register(engine);
        engine
            .register_fn("formula_concat", |a: Dynamic, b: Dynamic| {
                Ok::<_, Box<EvalAltResult>>(text(&a)? + text(&b)?.as_str())
            })
            .register_fn("formula_bool", |x: Dynamic, what: ImmutableString| {
                x.as_bool()
                    .or_else(|_| fail(&format!("{what} needs TRUE or FALSE, got {}", kind(&x))))
            })
            .register_fn("formula_isblank", |x: Dynamic| x.is_unit())
            .register_fn("formula_coalesce", |xs: Array| {
                xs.into_iter().find(|x| !x.is_unit()).unwrap_or_default()
            })
            .register_fn("formula_len", |x: Dynamic| {
                string(&x, "LEN").map(|s| INT::try_from(s.chars().count()).unwrap_or(INT::MAX))
            })
            .register_fn("formula_lower", |x: Dynamic| {
                string(&x, "LOWER").map(|s| s.to_lowercase())
            })
            .register_fn("formula_upper", |x: Dynamic| {
                string(&x, "UPPER").map(|s| s.to_uppercase())
            });
    }
}

fn register_compare(engine: &mut Engine) {
    engine
        .register_fn("formula_eq", |a: Dynamic, b: Dynamic| equal(&a, &b, "`=`"))
        .register_fn("formula_ne", |a: Dynamic, b: Dynamic| {
            equal(&a, &b, "`<>`").map(|e| !e)
        })
        .register_fn("formula_lt", |a: Dynamic, b: Dynamic| {
            order(&a, &b, "`<`", Ordering::is_lt)
        })
        .register_fn("formula_le", |a: Dynamic, b: Dynamic| {
            order(&a, &b, "`<=`", Ordering::is_le)
        })
        .register_fn("formula_gt", |a: Dynamic, b: Dynamic| {
            order(&a, &b, "`>`", Ordering::is_gt)
        })
        .register_fn("formula_ge", |a: Dynamic, b: Dynamic| {
            order(&a, &b, "`>=`", Ordering::is_ge)
        })
        .register_fn("formula_in", |x: Dynamic, xs: Array| contains(&x, &xs, 0))
        .register_fn("formula_in", |x: Dynamic, xs: Array, flags: INT| {
            contains(&x, &xs, flags)
        });
}

/// `IN`: as `=` compares, or as `loose_eq` in the loose mode.
pub(crate) fn contains(x: &Dynamic, xs: &Array, flags: INT) -> Result<bool, Box<EvalAltResult>> {
    for item in xs {
        let hit = if flags & LOOSE == 0 {
            equal(x, item, "IN")?
        } else {
            decyra_values::loose::eq(x, item)
        };
        if hit {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `=`: blank equals only blank; numbers, text and booleans compare within
/// their kind (text exactly, case matters); other pairs are errors.
pub(crate) fn equal(a: &Dynamic, b: &Dynamic, what: &str) -> Result<bool, Box<EvalAltResult>> {
    if a.is_unit() || b.is_unit() {
        return Ok(a.is_unit() && b.is_unit());
    }
    if let (Ok(x), Ok(y)) = (a.as_bool(), b.as_bool()) {
        return Ok(x == y);
    }
    order(a, b, what, Ordering::is_eq)
}

/// `<` and friends: two numbers or two texts; NaN compares as nothing.
pub(crate) fn order(
    a: &Dynamic,
    b: &Dynamic,
    what: &str,
    test: fn(Ordering) -> bool,
) -> Result<bool, Box<EvalAltResult>> {
    match ordering(a, b) {
        Compared::Mismatch => mismatch(a, b, what),
        Compared::Order(o) => Ok(o.is_some_and(test)),
    }
}

/// Two values compared: an order (none with a NaN), or no comparison.
enum Compared {
    Order(Option<Ordering>),
    Mismatch,
}

fn ordering(a: &Dynamic, b: &Dynamic) -> Compared {
    if let (Some(x), Some(y)) = (Num::get(a), Num::get(b)) {
        return Compared::Order(numbers::compare(x, y));
    }
    match (
        a.read_lock::<ImmutableString>(),
        b.read_lock::<ImmutableString>(),
    ) {
        (Some(x), Some(y)) => Compared::Order(Some(x.as_str().cmp(y.as_str()))),
        _ => Compared::Mismatch,
    }
}

fn mismatch<T>(a: &Dynamic, b: &Dynamic, what: &str) -> Result<T, Box<EvalAltResult>> {
    fail(&format!(
        "{what} cannot compare {} with {}",
        kind(a),
        kind(b)
    ))
}

fn string(x: &Dynamic, what: &str) -> Result<ImmutableString, Box<EvalAltResult>> {
    x.read_lock::<ImmutableString>().map_or_else(
        || fail(&format!("{what} needs text, got {}", kind(x))),
        |s| Ok(s.clone()),
    )
}

/// A value as `&` joins it: numbers in decimal, booleans `TRUE` / `FALSE`.
fn text(x: &Dynamic) -> Result<String, Box<EvalAltResult>> {
    if let Some(s) = x.read_lock::<ImmutableString>() {
        return Ok(s.to_string());
    }
    if let Ok(b) = x.as_bool() {
        return Ok(if b { "TRUE" } else { "FALSE" }.into());
    }
    match Num::get(x) {
        Some(Num::Int(i)) => Ok(i.to_string()),
        Some(Num::Float(f)) => Ok(f.to_string()),
        None => fail(&format!(
            "`&` needs text, numbers or TRUE/FALSE, got {}",
            kind(x)
        )),
    }
}
