//! The deviation methods on plain floats.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::kern::{F32_MAX, clip, dot, f32r, flag, maximum, sum};
use crate::stats::{Knots, Tail};

pub(crate) enum Method {
    /// Surprise against knot tables for the values at `positions` (table
    /// `k` for value `positions[k]`); ±inf take `beyond[k]`, NaN and values
    /// without a table 0.
    Knots {
        tables: Arc<Vec<Knots>>,
        positions: Arc<Vec<usize>>,
        beyond: Arc<Vec<f64>>,
    },
    /// Tail surprise; value `i` uses table `select[i]` (all in order when
    /// `select` is empty, by the event's context when `by_context`).
    Tail {
        tables: Arc<Vec<Tail>>,
        select: Arc<Select>,
    },
    /// `(x, else the center - center) / scale`, then missing flags.
    Standard {
        center: Arc<Vec<f64>>,
        scale: Arc<Vec<f64>>,
        flags: bool,
    },
    /// Robust scores: `log1p(max(x, 0))` where `log1p`, `(x - center) /
    /// scale`, NaN as 0, clipped to `±limit`; with components the
    /// reconstruction error `|z|² - |zP|²`.
    Robust(Box<Robust>),
}

pub(crate) enum Select {
    InOrder,
    Fixed(Vec<usize>),
    ByContext(FxHashMap<String, Vec<usize>>),
}

pub(crate) struct Robust {
    pub log1p: Arc<Vec<bool>>,
    pub center: Arc<Vec<f64>>,
    pub scale: Arc<Vec<f64>>,
    pub limit: f64,
    pub components: Option<Arc<Vec<Vec<f64>>>>,
    pub by_context: Arc<FxHashMap<String, Vec<Vec<f64>>>>,
}

/// What a method yields besides the values.
#[derive(Default)]
pub(crate) struct Extra {
    pub error: Option<f64>,
    pub context_error: Option<f64>,
}

fn round(x: f64, float32: bool) -> f64 {
    if float32 { f32r(x) } else { x }
}

impl Method {
    pub fn run(
        &self,
        x: &[f64],
        context: Option<&str>,
        float32: bool,
    ) -> Result<(Vec<f64>, Extra), String> {
        Ok(match self {
            Self::Knots {
                tables,
                positions,
                beyond,
            } => (
                knots(x, tables, positions, beyond, float32),
                Extra::default(),
            ),
            Self::Tail { tables, select } => (tail(x, tables, select, context)?, Extra::default()),
            Self::Standard {
                center,
                scale,
                flags,
            } => (
                standard(x, center, scale, *flags, float32),
                Extra::default(),
            ),
            Self::Robust(r) => r.run(x, context),
        })
    }

    /// The number of values the method expects (`None`: any).
    pub fn width(&self) -> Option<usize> {
        match self {
            Self::Standard { center, .. } => Some(center.len()),
            Self::Robust(r) => Some(r.center.len()),
            Self::Knots { .. } | Self::Tail { .. } => None,
        }
    }
}

fn knots(
    x: &[f64],
    tables: &[Knots],
    positions: &[usize],
    beyond: &[f64],
    float32: bool,
) -> Vec<f64> {
    let mut s = vec![0.0; x.len()];
    for (k, &i) in positions.iter().enumerate() {
        let Some(&xi) = x.get(i) else { continue };
        s[i] = if xi.is_infinite() {
            beyond.get(k).copied().unwrap_or(f64::NAN)
        } else if xi.is_nan() {
            0.0
        } else {
            tables[k].surprise(xi)
        };
    }
    s.into_iter().map(|v| round(v, float32)).collect()
}

fn tail(
    x: &[f64],
    tables: &[Tail],
    select: &Select,
    context: Option<&str>,
) -> Result<Vec<f64>, String> {
    let fixed: Option<&[usize]> = match select {
        Select::InOrder => None,
        Select::Fixed(ix) => Some(ix),
        Select::ByContext(by) => {
            let key = context.ok_or("deviation: `select` by context needs the input `context`")?;
            Some(
                by.get(key)
                    .ok_or_else(|| format!("deviation: no tables for context '{key}'"))?,
            )
        }
    };
    (x.iter().enumerate())
        .map(|(i, &xi)| {
            let at = match fixed {
                Some(ix) => *ix
                    .get(i)
                    .ok_or("deviation: fewer table indices than values")?,
                None => i,
            };
            Ok(tables.get(at).map_or(f64::NAN, |t| t.surprise(xi)))
        })
        .collect()
}

fn standard(x: &[f64], center: &[f64], scale: &[f64], flags: bool, float32: bool) -> Vec<f64> {
    let z = x.iter().zip(center).zip(scale).map(|((&xi, &c), &s)| {
        let d = round(
            round((if xi.is_nan() { c } else { xi }) - c, float32) / s,
            float32,
        );
        if float32 {
            clip(d, -F32_MAX, F32_MAX)
        } else {
            d
        }
    });
    let missing = x.iter().map(|v| flag(v.is_nan()));
    if flags {
        z.chain(missing).collect()
    } else {
        z.collect()
    }
}

impl Robust {
    fn run(&self, x: &[f64], context: Option<&str>) -> (Vec<f64>, Extra) {
        let z: Vec<f64> = (x.iter().enumerate())
            .map(|(i, &xi)| {
                let xi = if self.log1p[i] {
                    maximum(xi, 0.0).ln_1p()
                } else {
                    xi
                };
                let s = (xi - self.center[i]) / self.scale[i];
                clip(if s.is_nan() { 0.0 } else { s }, -self.limit, self.limit)
            })
            .collect();
        let Some(rows) = &self.components else {
            return (z, Extra::default());
        };
        let squares: Vec<f64> = z.iter().map(|v| v * v).collect();
        let zz = sum(&squares);
        let error = residual(&z, zz, rows);
        let by = context.and_then(|c| self.by_context.get(c));
        let context_error = by.map_or(error, |rows| residual(&z, zz, rows));
        let extra = Extra {
            error: Some(error),
            context_error: Some(context_error),
        };
        (z, extra)
    }
}

/// `|z|² - Σ (z·row)²`, numpy's pairwise sums, dot products in order.
fn residual(z: &[f64], zz: f64, rows: &[Vec<f64>]) -> f64 {
    let p: Vec<f64> = rows.iter().map(|r| dot(z, r)).map(|d| d * d).collect();
    zz - sum(&p)
}
