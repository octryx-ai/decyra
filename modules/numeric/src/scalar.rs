//! numpy's element functions on single numbers, with numpy's handling of NaN
//! and infinity (`loops_minmax`, `npy_math`). Native, because scripts call
//! them per element and a script function call costs far more. Integers are
//! taken as floats; anything else counts as NaN.

use rhai::{Dynamic, FLOAT};

pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_fn("isfinite", |x: Dynamic| number(&x).is_finite())
        .register_fn("maximum", |a: Dynamic, b: Dynamic| {
            maximum(number(&a), number(&b))
        })
        .register_fn("minimum", |a: Dynamic, b: Dynamic| {
            minimum(number(&a), number(&b))
        })
        .register_fn("fmax", |a: Dynamic, b: Dynamic| {
            fmax(number(&a), number(&b))
        })
        .register_fn("clip", |x: Dynamic, lo: Dynamic, hi: Dynamic| {
            clip(number(&x), number(&lo), number(&hi))
        })
        .register_fn("nan_to_num", |x: Dynamic| nan_to_num(number(&x), 0.0))
        .register_fn("nan_to_num", |x: Dynamic, nan: Dynamic| {
            nan_to_num(number(&x), number(&nan))
        })
        .register_fn("rint", |x: Dynamic| number(&x).round_ties_even())
        // Typed: Rhai's own sign(FLOAT) fails for NaN, numpy's gives NaN.
        .register_fn("sign", sign)
        .register_fn("sign", |x: rhai::INT| sign(number(&Dynamic::from_int(x))));
}

#[allow(clippy::cast_precision_loss)]
fn number(x: &Dynamic) -> FLOAT {
    x.as_float()
        .or_else(|_| x.as_int().map(|i| i as FLOAT))
        .unwrap_or(FLOAT::NAN)
}

/// `np.sign`: 1, -1, 0 for either zero, NaN for NaN.
pub(crate) fn sign(x: FLOAT) -> FLOAT {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else if x.is_nan() {
        x
    } else {
        0.0
    }
}

/// `np.maximum`: NaN in either argument gives NaN.
pub(crate) fn maximum(a: FLOAT, b: FLOAT) -> FLOAT {
    if a >= b || a.is_nan() { a } else { b }
}

/// `np.minimum`: NaN in either argument gives NaN.
fn minimum(a: FLOAT, b: FLOAT) -> FLOAT {
    if a <= b || a.is_nan() { a } else { b }
}

/// `np.fmax`: a NaN argument is ignored.
fn fmax(a: FLOAT, b: FLOAT) -> FLOAT {
    if a >= b || b.is_nan() { a } else { b }
}

/// `np.clip` with scalar bounds: NaN stays NaN.
pub(crate) fn clip(x: FLOAT, lo: FLOAT, hi: FLOAT) -> FLOAT {
    if x.is_nan() {
        return x;
    }
    let low = if x > lo { x } else { lo };
    if low < hi { low } else { hi }
}

/// `np.nan_to_num`: NaN to `nan`, infinities to the largest finite floats.
fn nan_to_num(x: FLOAT, nan: FLOAT) -> FLOAT {
    if x.is_nan() {
        nan
    } else if x == FLOAT::INFINITY {
        FLOAT::MAX
    } else if x == FLOAT::NEG_INFINITY {
        FLOAT::MIN
    } else {
        x
    }
}
