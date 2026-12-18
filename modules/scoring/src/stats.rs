//! Reference distributions, typed: knot tables (an ECDF as knots), tail
//! tables (a grid with tail probabilities), and reductions over groups.
//! The same operations as the script functions of module `stats`
//! (`knot_surprise`, `tail_surprise`, `group_nanmax`, `group_nanmean`).

use serde_json::Value;

use crate::json;
use crate::kern::{minimum, sum};
use crate::tables::Fallible;

/// A knot table `{u, c, l, n}`: sorted values `u`, counts at or below
/// (`c`) and below (`l`) each, out of `n`.
pub(crate) struct Knots {
    at: Vec<f64>,
    le: Vec<f64>,
    lt: Vec<f64>,
    n: f64,
}

impl Knots {
    pub fn parse(v: &Value) -> Fallible<Self> {
        let k = Self {
            at: json::floats(json::field(v, "u")?)?,
            le: json::floats(json::field(v, "c")?)?,
            lt: json::floats(json::field(v, "l")?)?,
            n: json::number(json::field(v, "n")?),
        };
        if k.at.is_empty() || k.le.len() != k.at.len() || k.lt.len() != k.at.len() {
            return Err("knot table: u, c and l differ in length or are empty".into());
        }
        Ok(k)
    }

    /// `-ln p` of a finite value: the smaller tail probability, linear
    /// between knots, clipped to `[1/n, 1]`.
    pub fn surprise(&self, x: f64) -> f64 {
        -self.p(x).ln()
    }

    #[allow(clippy::float_cmp)]
    fn p(&self, x: f64) -> f64 {
        let last = self.at.len() - 1;
        let below = self.at.partition_point(|&v| v <= x);
        if below == 0 {
            return clip_p(0.0, self.n);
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
        clip_p(minimum(le / self.n, 1.0 - lt / self.n), self.n)
    }
}

/// `np.clip(p, 1 / n, 1)`.
fn clip_p(p: f64, n: f64) -> f64 {
    if p.is_nan() {
        return p;
    }
    let low = if p > 1.0 / n { p } else { 1.0 / n };
    if low < 1.0 { low } else { 1.0 }
}

/// A tail table `[grid, p]`: `-ln(1 - p)` of the last grid point at or
/// below a value, 0 below the grid, NaN for NaN.
pub(crate) struct Tail {
    grid: Vec<f64>,
    p: Vec<f64>,
}

impl Tail {
    pub fn parse(v: &Value) -> Fallible<Self> {
        match json::list(v)? {
            [grid, p, ..] => {
                let t = Self {
                    grid: json::floats(grid)?,
                    p: json::floats(p)?,
                };
                if t.p.len() < t.grid.len() {
                    return Err("tail table: p is shorter than the grid".into());
                }
                Ok(t)
            }
            _ => Err("a tail table is [grid, p]".into()),
        }
    }

    pub fn list(v: &Value) -> Fallible<Vec<Self>> {
        json::list(v)?.iter().map(Self::parse).collect()
    }

    pub fn surprise(&self, x: f64) -> f64 {
        if x.is_nan() {
            return f64::NAN;
        }
        let below = self.grid.partition_point(|&g| g <= x);
        if below == 0 {
            return 0.0;
        }
        -(-self.p[below - 1]).ln_1p()
    }
}

/// How values of a group reduce to one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Reduce {
    /// `np.nanmax`: the largest, NaN ignored; NaN when all are NaN.
    Max,
    /// `np.nanmean`: NaN as 0 in numpy's pairwise sum, divided by the
    /// number of the others; NaN when all are NaN.
    Mean,
    /// Added in order (`s += x`), NaN propagating.
    Sum,
}

impl Reduce {
    pub fn apply(self, values: &[f64], group: &[usize]) -> f64 {
        match self {
            Self::Max => group.iter().map(|&i| values[i]).fold(f64::NAN, |m, x| {
                if !x.is_nan() && (m.is_nan() || x > m) {
                    x
                } else {
                    m
                }
            }),
            Self::Mean => nanmean(group.iter().map(|&i| values[i])),
            Self::Sum => group.iter().fold(0.0, |s, &i| s + values[i]),
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn nanmean(values: impl Iterator<Item = f64>) -> f64 {
    let picked: Vec<f64> = values.collect();
    let count = picked.iter().filter(|x| !x.is_nan()).count();
    if count == 0 {
        return f64::NAN;
    }
    let zeroed: Vec<f64> = picked
        .iter()
        .map(|&x| if x.is_nan() { 0.0 } else { x })
        .collect();
    sum(&zeroed) / count as f64
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn knots_and_tails_follow_the_script_functions() {
        let k =
            Knots::parse(&json!({"u": [1.0, 2.0, 3.0], "c": [1, 2, 3], "l": [0, 1, 2], "n": 3}))
                .unwrap();
        assert_eq!(k.surprise(0.0), -(1.0f64 / 3.0).ln());
        assert_eq!(k.surprise(3.0), -(1.0 - 2.0f64 / 3.0).ln());
        let t = Tail::parse(&json!([[0.0, 1.0], [0.5, 0.9]])).unwrap();
        assert_eq!(t.surprise(-1.0), 0.0);
        assert_eq!(t.surprise(1.5), -(-0.9f64).ln_1p());
        assert!(t.surprise(f64::NAN).is_nan());
    }

    #[test]
    fn reductions_ignore_nan_as_numpy_does() {
        let v = [1.0, f64::NAN, 3.0];
        assert_eq!(Reduce::Max.apply(&v, &[0, 1, 2]), 3.0);
        assert_eq!(Reduce::Mean.apply(&v, &[0, 1, 2]), 2.0);
        assert!(Reduce::Max.apply(&v, &[1]).is_nan());
        assert!(Reduce::Sum.apply(&v, &[0, 1]).is_nan());
    }
}
