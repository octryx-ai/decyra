//! Module `stats`: statistical lookups on data tables for scripts, native
//! because scripts would run them per element. The tables come from `data`
//! nodes and are read in place.
//!
//! - `searchsorted(xs, x)` / `searchsorted(xs, x, "right")`: numpy's
//!   `searchsorted` on a sorted list: the first index whose value is `>= x`
//!   ("left") or `> x` ("right"); NaN sorts last.
//! - `knot_surprise(knots, x)`: `-ln p` of a finite `x` against a knot table
//!   `#{u, c, l, n}` (see `knots.rs`); `knot_surprise(tables, xs)` for each
//!   value with its own table, NaN for non-finite values.
//! - `category_key(parts, radix[, valid])`, `category_code(x, radix)`,
//!   `bucket(x, edges)`: integer keys of categorical parts (see `keys.rs`).
//! - `tail_surprise(tables[, index], xs)`, `group_nanmax(values, groups)`,
//!   `group_nanmean(values, groups)`: tails against quantile tables and
//!   group reductions (see `tails.rs`).
//! - `score_lookup(tables, comps, no_observation, unknown_context)`: scores
//!   from two-level lookup tables (see `lookup.rs`).
//! - `centroid_argmin(z, centroids[, norms])`: nearest centroid as numpy
//!   code computes it (see `centroids.rs`).
//! - `backoff(table, obs, chain, alpha, sep, bsep)`: back-off probability of
//!   an observation over a chain of contexts (see `backoff.rs`).

use decyra_sdk::{Registry, ScriptPackage, Table};
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

mod backoff;
mod centroids;
mod keys;
mod knots;
mod lookup;
mod tails;

decyra_sdk::register!("stats", register);

fn register(registry: &mut Registry) {
    registry.script_package(Stats);
}

struct Stats;

type Fallible<T> = Result<T, Box<EvalAltResult>>;

impl ScriptPackage for Stats {
    fn register(&self, engine: &mut rhai::Engine) {
        engine
            .register_fn("searchsorted", |xs: Table, x: Dynamic| {
                search(&floats(&xs), number(&x), false)
            })
            .register_fn("searchsorted", |xs: Table, x: Dynamic, side: &str| {
                side_search(&floats(&xs), &x, side)
            })
            .register_fn("searchsorted", |xs: Array, x: Dynamic| {
                search(&array_floats(&xs), number(&x), false)
            })
            .register_fn("searchsorted", |xs: Array, x: Dynamic, side: &str| {
                side_search(&array_floats(&xs), &x, side)
            })
            .register_fn("knot_surprise", |knots: Table, x: FLOAT| {
                knots::surprise(&knots, x)
            })
            .register_fn("knot_surprise", |tables: Table, xs: Array| {
                knots::surprises(&tables, &xs)
            })
            .register_fn(
                "backoff",
                |table: Table, obs: &str, chain: Array, alpha: FLOAT, sep: &str, bsep: &str| {
                    backoff::probability(&table, obs, &chain, alpha, &backoff::Keys { sep, bsep })
                },
            );
        keys::register(engine);
        tails::register(engine);
        lookup::register(engine);
        centroids::register(engine);
    }
}

/// The floats of a list (data table or array).
pub(crate) fn floats_of(xs: &Dynamic) -> Fallible<Vec<FLOAT>> {
    if let Some(t) = xs.read_lock::<Table>() {
        return Ok(floats(&t).into_owned());
    }
    xs.read_lock::<Array>()
        .map(|a| array_floats(&a))
        .ok_or_else(|| "expected a list of numbers".into())
}

fn side_search(xs: &[FLOAT], x: &Dynamic, side: &str) -> Fallible<INT> {
    match side {
        "left" => Ok(search(xs, number(x), false)),
        "right" => Ok(search(xs, number(x), true)),
        _ => Err(format!("searchsorted: side '{side}' is neither 'left' nor 'right'").into()),
    }
}

/// numpy's order: NaN after every number.
pub(crate) fn search(xs: &[FLOAT], x: FLOAT, right: bool) -> INT {
    let before = |v: FLOAT| {
        if x.is_nan() {
            !v.is_nan()
        } else if right {
            v <= x
        } else {
            v < x
        }
    };
    INT::try_from(xs.partition_point(|&v| before(v))).unwrap_or(INT::MAX)
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn number(x: &Dynamic) -> FLOAT {
    x.as_float()
        .or_else(|_| x.as_int().map(|i| i as FLOAT))
        .unwrap_or(FLOAT::NAN)
}

pub(crate) fn floats(t: &Table) -> std::borrow::Cow<'_, [FLOAT]> {
    t.floats().map_or_else(
        || array_floats(&t.values()).into(),
        std::borrow::Cow::Borrowed,
    )
}

fn array_floats(xs: &Array) -> Vec<FLOAT> {
    xs.iter().map(number).collect()
}

/// numpy's `np.sum` (pairwise) of a float64 slice.
pub(crate) fn pairwise_sum(values: &[FLOAT]) -> FLOAT {
    decyra_module_numeric::np_sum(values)
}
