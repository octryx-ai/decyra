//! Module `numeric`: numeric functions for scripts that Rhai lacks.
//!
//! - `log1p(x)`: `ln(1 + x)` without losing precision for small `x`;
//!   `expm1(x)`: `exp(x) - 1` likewise.
//! - float32, for code that numpy runs on float32 arrays (scripts only have
//!   64-bit floats): `f32(x)` rounds to the nearest float32 (kept as a 64-bit
//!   value). One `+ - * /` or `sqrt` of float32 values in 64 bits, rounded
//!   with `f32`, is exactly the float32 result: 64-bit floats have more than
//!   twice the precision, so the double rounding is exact. Functions that
//!   need the float32 algorithm itself have their own name: `log1p_f32`.
//!
//! - `sum(xs)`: numpy's `np.sum` of a float64 array (pairwise summation,
//!   8-way unrolled), the same order and so the same bits as numpy.
//! - `sum_f32(xs)`: the same summation in float32 (`np.sum` / `np.mean` of
//!   a float32 array), each value rounded to float32 first.
//! - `partition(xs, kth)`: `np.partition` of a float array as numpy's generic
//!   introselect leaves it (`select.rs`); the order matters for sums over a
//!   part of it.
//! - `dot(a, b)`: the products added in order, without fused multiply-add.
//!   numpy hands `@` to a BLAS library whose order differs between libraries
//!   (`Accelerate`, `OpenBLAS` ...); this one is fixed and the same everywhere.
//!
//! - numpy's element functions on numbers (`scalar.rs`): `isfinite`,
//!   `maximum`, `minimum`, `fmax`, `clip`, `nan_to_num`, `rint`, `sign`.
//!
//! - the same on whole arrays (`vector.rs`): `add`, `subtract`, `multiply`,
//!   `divide`, `where`, `isnan`, `f32`, `log1p`, `abs`, `sign`, `maximum`,
//!   `clip`, and
//!   `gather(row, names)` (a row's values by name, text read as Python's
//!   `float()`), `to_map(keys, values)` (the reverse), `take`, `scatter`,
//!   `isinf`.
//!
//! `sum` and `dot` take their first array by reference when it is a variable;
//! `dot` also takes a data table row as its second argument (no copy).
//!
//! The math functions call the platform's math library, as numpy does;
//! results can differ in the last bit between operating systems.

use decyra_sdk::{Registry, ScriptPackage, Table};
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

mod scalar;
pub mod select;
mod vector;

decyra_sdk::register!("numeric", register);

fn register(registry: &mut Registry) {
    registry.script_package(Numeric);
}

struct Numeric;

impl ScriptPackage for Numeric {
    fn register(&self, engine: &mut rhai::Engine) {
        engine
            .register_fn("f32", f32_of)
            .register_fn("f32", |x: INT| f32_of(x as FLOAT))
            .register_fn("log1p", FLOAT::ln_1p)
            .register_fn("expm1", FLOAT::exp_m1)
            .register_fn("log1p_f32", |x: FLOAT| float32(x, f32::ln_1p))
            .register_fn("sum", |xs: &mut Array| 0.0 + pairwise(&floats(xs), -0.0))
            .register_fn("sum_f32", |xs: Array| sum_f32(&xs))
            .register_fn("partition", |xs: Array, kth: INT| partition(&xs, kth))
            .register_fn("dot", |a: &mut Array, b: Array| {
                dot(&floats(a), &floats(&b))
            })
            .register_fn("dot", |a: &mut Array, b: Table| {
                dot(&floats(a), &table_floats(&b))
            });
        scalar::register(engine);
        vector::register(engine);
    }
}

#[allow(clippy::cast_possible_truncation)]
fn f32_of(x: FLOAT) -> FLOAT {
    FLOAT::from(x as f32)
}

/// A float32 function on the float32 value of `x`.
#[allow(clippy::cast_possible_truncation)]
fn float32(x: FLOAT, f: fn(f32) -> f32) -> FLOAT {
    FLOAT::from(f(x as f32))
}

/// Numbers of a data table list, without copying a list of floats twice.
fn table_floats(t: &Table) -> std::borrow::Cow<'_, [FLOAT]> {
    t.floats()
        .map_or_else(|| floats(&t.values()).into(), std::borrow::Cow::Borrowed)
}

/// Numbers of an array; anything else counts as NaN.
#[allow(clippy::cast_precision_loss)]
fn floats(xs: &Array) -> Vec<FLOAT> {
    xs.iter()
        .map(|x| {
            x.as_float()
                .or_else(|_| x.as_int().map(|i| i as FLOAT))
                .unwrap_or(FLOAT::NAN)
        })
        .collect()
}

fn sum_f32(xs: &Array) -> FLOAT {
    np_sum_f32(&floats(xs))
}

/// `np.sum` of the values as a float32 array (each value rounded to
/// float32, numpy's float32 pairwise sum), for other modules.
#[allow(clippy::cast_possible_truncation)]
pub fn np_sum_f32(xs: &[FLOAT]) -> FLOAT {
    let values: Vec<f32> = xs.iter().map(|&x| x as f32).collect();
    FLOAT::from(0.0 + pairwise(&values, -0.0))
}

fn partition(xs: &Array, kth: INT) -> Result<Array, Box<EvalAltResult>> {
    let mut values = floats(xs);
    let k = usize::try_from(kth)
        .ok()
        .filter(|&k| k < values.len())
        .ok_or_else(|| {
            format!(
                "partition: kth {kth} out of bounds for {} values",
                values.len()
            )
        })?;
    select::partition(&mut values, k);
    Ok(values.into_iter().map(Dynamic::from_float).collect())
}

/// `np.sum` of a float64 slice (identity 0 plus numpy's pairwise sum), for
/// other modules' functions.
pub fn np_sum(values: &[FLOAT]) -> FLOAT {
    0.0 + pairwise(values, -0.0)
}

/// numpy's `pairwise_sum` (`loops_utils.h.src`), in the precision of `T`
/// (float64, or float32 for float32 arrays); `zero` is -0.0.
fn pairwise<T: Copy + std::ops::Add<Output = T> + std::ops::AddAssign>(a: &[T], zero: T) -> T {
    let n = a.len();
    if n < 8 {
        return a.iter().fold(zero, |sum, &x| sum + x);
    }
    if n <= 128 {
        let mut r = [zero; 8];
        r.copy_from_slice(&a[..8]);
        let blocks = n - n % 8;
        for chunk in a[8..blocks].as_chunks::<8>().0 {
            for (lane, &x) in r.iter_mut().zip(chunk) {
                *lane += x;
            }
        }
        let head = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        return a[blocks..].iter().fold(head, |sum, &x| sum + x);
    }
    let half = n / 2;
    let half = half - half % 8;
    pairwise(&a[..half], zero) + pairwise(&a[half..], zero)
}

/// Products added in order; NaN when the lengths differ.
fn dot(a: &[FLOAT], b: &[FLOAT]) -> FLOAT {
    if a.len() != b.len() {
        return FLOAT::NAN;
    }
    a.iter().zip(b).fold(0.0, |sum, (x, y)| sum + x * y)
}
