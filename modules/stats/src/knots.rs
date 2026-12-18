//! Surprise of a value against a knot table: the empirical count of values
//! `<=` / `<` each knot, interpolated linearly between knots.
//!
//! Table `#{u, c, l, n}`: knots `u` (strictly increasing), `c[i]` = count of
//! values `<= u[i]`, `l[i]` = count of values `< u[i]`, `n` = all values.
//! With `a` = number of knots `<= x`, minus 1:
//!
//! ```text
//! a < 0           le = lt = 0
//! x == u[a]       le = c[a], lt = l[a]
//! a >= last       le = lt = n
//! otherwise       le = lt = c[a] + (l[a+1] - c[a]) * (x - u[a]) / (u[a+1] - u[a])
//! p = clip(min(le / n, 1 - lt / n), 1 / n, 1),  surprise = -ln p
//! ```
//!
//! In float64, in this order. Only finite `x`: what NaN and infinities mean
//! is up to the caller.

use decyra_sdk::Table;
use rhai::{EvalAltResult, FLOAT};

pub(crate) fn surprise(knots: &Table, x: FLOAT) -> Result<FLOAT, Box<EvalAltResult>> {
    let part = |name: &str| -> Result<Table, Box<EvalAltResult>> {
        knots
            .get(name)
            .try_cast::<Table>()
            .ok_or_else(|| format!("knot_surprise: no list '{name}'").into())
    };
    let (knot, le, lt) = (part("u")?, part("c")?, part("l")?);
    let table = Knots {
        at: floats(&knot, "u")?,
        le: floats(&le, "c")?,
        lt: floats(&lt, "l")?,
        n: knots
            .get("n")
            .as_float()
            .map_err(|_| "knot_surprise: no number 'n'")?,
    };
    if !x.is_finite() {
        return Err(format!("knot_surprise: {x} is not finite").into());
    }
    if table.at.is_empty() || table.le.len() != table.at.len() || table.lt.len() != table.at.len() {
        return Err("knot_surprise: u, c and l differ in length or are empty".into());
    }
    Ok(-table.p(x).ln())
}

fn floats<'a>(t: &'a Table, name: &str) -> Result<&'a [FLOAT], Box<EvalAltResult>> {
    t.floats()
        .ok_or_else(|| format!("knot_surprise: '{name}' is not a list of floats").into())
}

/// The lists u, c, l and the total n of one table.
struct Knots<'a> {
    at: &'a [FLOAT],
    le: &'a [FLOAT],
    lt: &'a [FLOAT],
    n: FLOAT,
}

impl Knots<'_> {
    #[allow(clippy::float_cmp)]
    fn p(&self, x: FLOAT) -> FLOAT {
        let last = self.at.len() - 1;
        let below = self.at.partition_point(|&v| v <= x);
        if below == 0 {
            return clip(0.0, self.n); // le = lt = 0: min(0 / n, 1 - 0 / n) = 0
        }
        let a = below - 1;
        let (le, lt) = if self.at[a] == x {
            (self.le[a], self.lt[a])
        } else if a >= last {
            (self.n, self.n)
        } else {
            let frac = (x - self.at[a]) / (self.at[a + 1] - self.at[a]);
            let between = self.le[a] + (self.lt[a + 1] - self.le[a]) * frac;
            (between, between)
        };
        clip(minimum(le / self.n, 1.0 - lt / self.n), self.n)
    }
}

/// `np.minimum` (NaN propagates).
fn minimum(a: FLOAT, b: FLOAT) -> FLOAT {
    if a <= b || a.is_nan() { a } else { b }
}

/// `np.clip(p, 1 / n, 1)`.
fn clip(p: FLOAT, n: FLOAT) -> FLOAT {
    if p.is_nan() {
        return p;
    }
    let low = if p > 1.0 / n { p } else { 1.0 / n };
    if low < 1.0 { low } else { 1.0 }
}

/// `surprise` for each value with its own table (lists of the same length);
/// NaN for a non-finite value.
pub(crate) fn surprises(
    tables: &Table,
    xs: &rhai::Array,
) -> Result<rhai::Array, Box<EvalAltResult>> {
    if tables.len() != xs.len() {
        return Err(format!(
            "knot_surprise: {} tables and {} values",
            tables.len(),
            xs.len()
        )
        .into());
    }
    xs.iter()
        .enumerate()
        .map(|(i, x)| {
            let x = crate::number(x);
            if !x.is_finite() {
                return Ok(rhai::Dynamic::from_float(FLOAT::NAN));
            }
            let knots = tables
                .at(i64::try_from(i).unwrap_or(i64::MAX))
                .and_then(rhai::Dynamic::try_cast::<Table>)
                .ok_or("knot_surprise: a table is missing")?;
            surprise(&knots, x).map(rhai::Dynamic::from_float)
        })
        .collect()
}
