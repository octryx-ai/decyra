//! Legacy adapters for loose calculations.

use crate::native::number::{float_text, whole_text};
pub use crate::native::{Round, text_number};
use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, INT, ImmutableString};

use crate::table::{Node, Table};

/// A value as a number: floats as they are, integers widened, `true` 1,
/// `false` 0, text read leniently (`text_number`), anything else 0.
pub fn num(v: &Dynamic) -> FLOAT {
    if let Ok(x) = v.as_float() {
        return x;
    }
    if let Ok(i) = v.as_int() {
        #[allow(clippy::cast_precision_loss)]
        return i as FLOAT;
    }
    if let Ok(b) = v.as_bool() {
        return if b { 1.0 } else { 0.0 };
    }
    v.read_lock::<ImmutableString>()
        .map_or(0.0, |s| text_number(&s))
}

/// A value as text: text as it is, a whole float below 1e15 without a
/// fraction (`3`), other floats as Python writes them (`0.5`, `1e+16`),
/// integers in decimal, `true` "1", `false` "0", anything else "".
pub fn text(v: &Dynamic) -> ImmutableString {
    if let Some(s) = v.read_lock::<ImmutableString>() {
        return s.clone();
    }
    if let Ok(x) = v.as_float() {
        return float_text(x).into();
    }
    if let Ok(i) = v.as_int() {
        return i.to_string().into();
    }
    match v.as_bool() {
        Ok(true) => "1".into(),
        Ok(false) => "0".into(),
        Err(_) => ImmutableString::new(),
    }
}

/// A value as a truth value: numbers other than 0 (NaN too), text other
/// than "", "0", "false" and "False"; anything else is false.
pub fn truth(v: &Dynamic) -> bool {
    if let Ok(b) = v.as_bool() {
        return b;
    }
    if let Ok(x) = v.as_float() {
        return x != 0.0;
    }
    if let Ok(i) = v.as_int() {
        return i != 0;
    }
    v.read_lock::<ImmutableString>()
        .is_some_and(|s| !matches!(s.as_str(), "" | "0" | "false" | "False"))
}

/// A float that is a whole number in `INT`'s range, as an `INT`.
pub fn whole(x: FLOAT) -> Option<rhai::INT> {
    #[allow(clippy::cast_precision_loss)]
    const LIMIT: FLOAT = rhai::INT::MAX as FLOAT;
    #[allow(clippy::cast_possible_truncation)]
    (x.fract() == 0.0 && x.abs() < LIMIT).then_some(x as rhai::INT)
}

/// A value as a whole number (`round`) within `[lo, hi]`; NaN stays NaN.
pub fn int_in(v: &Dynamic, lo: FLOAT, hi: FLOAT, round: Round) -> FLOAT {
    let x = round.apply(num(v));
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// A value as a number, raised to `lo`, then lowered to `hi`; a bound
/// `None` is open.
pub fn num_in(v: &Dynamic, lo: Option<FLOAT>, hi: Option<FLOAT>) -> FLOAT {
    let mut x = num(v);
    if let Some(lo) = lo.filter(|lo| x < *lo) {
        x = lo;
    }
    if let Some(hi) = hi.filter(|hi| x > *hi) {
        x = hi;
    }
    x
}

/// A value as one of `categories`: a name in the list, or a position
/// (a number, or text of a whole number) within it; else `default`.
pub fn category(v: &Dynamic, categories: &[Dynamic], default: &Dynamic) -> Dynamic {
    let position = if let Some(s) = v.read_lock::<ImmutableString>() {
        if categories.iter().any(|c| same_text(c, &s)) {
            return Dynamic::from(s.clone());
        }
        whole_text(&s)
    } else {
        let x = num(v).trunc();
        #[allow(clippy::cast_possible_truncation)]
        (x.is_finite() && x.abs() < 9.0e18).then_some(x as INT)
    };
    position
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| categories.get(i))
        .map_or_else(|| default.clone(), Clone::clone)
}

fn same_text(c: &Dynamic, s: &str) -> bool {
    c.read_lock::<ImmutableString>()
        .is_some_and(|c| c.as_str() == s)
}

/// Equal as text when either is text, else as numbers.
pub fn eq(a: &Dynamic, b: &Dynamic) -> bool {
    match (
        a.read_lock::<ImmutableString>(),
        b.read_lock::<ImmutableString>(),
    ) {
        (Some(x), Some(y)) => *x == *y,
        (Some(x), None) => *x == text(b),
        (None, Some(y)) => text(a) == *y,
        // Exact float comparison is the rule here.
        #[allow(clippy::float_cmp)]
        (None, None) => num(a) == num(b),
    }
}

/// Less as text when both are text, else as numbers.
pub fn lt(a: &Dynamic, b: &Dynamic) -> bool {
    match (
        a.read_lock::<ImmutableString>(),
        b.read_lock::<ImmutableString>(),
    ) {
        (Some(x), Some(y)) => x.as_str() < y.as_str(),
        _ => num(a) < num(b),
    }
}

/// Joined when both are text, else the sum of the numbers.
fn add(a: &Dynamic, b: &Dynamic) -> Dynamic {
    match (
        a.read_lock::<ImmutableString>(),
        b.read_lock::<ImmutableString>(),
    ) {
        (Some(x), Some(y)) => Dynamic::from(x.clone() + y.as_str()),
        _ => Dynamic::from_float(num(a) + num(b)),
    }
}

/// `f` on the elements of an array or a list table, without copying them.
pub fn with_items<R>(v: &Dynamic, f: impl FnOnce(&[Dynamic]) -> R) -> Option<R> {
    if let Some(array) = v.read_lock::<Array>() {
        return Some(f(&array));
    }
    let table = v.read_lock::<Table>()?;
    match &*table.0 {
        Node::List(items) => Some(f(items)),
        Node::Floats(_) => Some(f(&table.values())),
        Node::Record(_) => None,
    }
}

fn bound(v: &Dynamic) -> Option<FLOAT> {
    (!v.is_unit()).then(|| num(v))
}

type Out<T> = Result<T, Box<EvalAltResult>>;

/// `to_num`, `to_text`, `to_truth`, `to_int_in`, `to_num_in`,
/// `to_category`, `loose_eq`, `loose_lt`, `loose_add`.
pub fn register(engine: &mut Engine) {
    engine
        .register_fn("to_num", |v: Dynamic| num(&v))
        .register_fn("to_text", |v: Dynamic| text(&v))
        .register_fn("to_truth", |v: Dynamic| truth(&v))
        .register_fn("to_int_in", |v: Dynamic, lo: FLOAT, hi: FLOAT| {
            int_in(&v, lo, hi, Round::Truncate)
        })
        .register_fn(
            "to_int_in",
            |v: Dynamic, lo: FLOAT, hi: FLOAT, round: &str| -> Out<FLOAT> {
                Ok(int_in(&v, lo, hi, Round::parse(round)?))
            },
        )
        .register_fn("to_num_in", |v: Dynamic, lo: Dynamic, hi: Dynamic| {
            num_in(&v, bound(&lo), bound(&hi))
        })
        .register_fn(
            "to_category",
            |v: Dynamic, categories: Dynamic, default: Dynamic| -> Out<Dynamic> {
                with_items(&categories, |list| category(&v, list, &default))
                    .ok_or_else(|| "to_category: categories must be a list".into())
            },
        )
        .register_fn("loose_eq", |a: Dynamic, b: Dynamic| eq(&a, &b))
        .register_fn("loose_lt", |a: Dynamic, b: Dynamic| lt(&a, &b))
        .register_fn("loose_add", |a: Dynamic, b: Dynamic| add(&a, &b));
}
