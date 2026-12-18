//! Nearest centroid of a vector, in the two forms numpy code uses:
//!
//! - `centroid_argmin(z, centroids, norms)`: k-means by expansion,
//!   `norms[k] - 2 * dot(z, centroids[k])` (products added in order), then
//!   numpy's `argmin` (the first NaN wins, else the first minimum).
//! - `centroid_argmin(z, centroids)`: the squared distance as numpy's sum of
//!   the squared differences (pairwise summation); the first distance, then
//!   each strictly smaller one (a loop `if d < best`), so a NaN wins only as
//!   the first.
//!
//! `centroids` is a data table (list of rows) or an array; the index is an
//! integer.

use decyra_sdk::Table;
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

type Fallible<T> = Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_fn(
            "centroid_argmin",
            |z: Array, centroids: Dynamic, norms: Dynamic| {
                by_expansion(&floats(&z), &rows(&centroids)?, &crate::floats_of(&norms)?)
            },
        )
        .register_fn("centroid_argmin", |z: Array, centroids: Dynamic| {
            by_distance(&floats(&z), &rows(&centroids)?)
        });
}

fn by_expansion(z: &[FLOAT], rows: &[Vec<FLOAT>], norms: &[FLOAT]) -> Fallible<INT> {
    if norms.len() != rows.len() {
        return Err(format!(
            "centroid_argmin: {} centroids and {} norms",
            rows.len(),
            norms.len()
        )
        .into());
    }
    let mut best: Option<(usize, FLOAT)> = None;
    for (k, row) in rows.iter().enumerate() {
        let d = norms[k] - 2.0 * dot(z, row)?;
        if d.is_nan() {
            return index(k);
        }
        if best.is_none_or(|(_, low)| d < low) {
            best = Some((k, d));
        }
    }
    index(best.map_or(0, |(k, _)| k))
}

fn by_distance(z: &[FLOAT], rows: &[Vec<FLOAT>]) -> Fallible<INT> {
    let mut best: Option<(usize, FLOAT)> = None;
    for (k, row) in rows.iter().enumerate() {
        if row.len() != z.len() {
            return Err(format!(
                "centroid_argmin: centroid {k} has {} values, z {}",
                row.len(),
                z.len()
            )
            .into());
        }
        let squares: Vec<FLOAT> = z.iter().zip(row).map(|(x, c)| (x - c) * (x - c)).collect();
        let d = crate::pairwise_sum(&squares);
        if best.is_none_or(|(_, low)| d < low) {
            best = Some((k, d));
        }
    }
    index(best.map_or(0, |(k, _)| k))
}

/// Products added in order, without fused multiply-add.
fn dot(a: &[FLOAT], b: &[FLOAT]) -> Fallible<FLOAT> {
    if a.len() != b.len() {
        return Err(format!(
            "centroid_argmin: z has {} values, a centroid {}",
            a.len(),
            b.len()
        )
        .into());
    }
    Ok(a.iter().zip(b).fold(0.0, |sum, (x, y)| sum + x * y))
}

fn rows(centroids: &Dynamic) -> Fallible<Vec<Vec<FLOAT>>> {
    let items = if let Some(t) = centroids.read_lock::<Table>() {
        t.values()
    } else {
        centroids
            .clone()
            .into_array()
            .map_err(|t| format!("centroid_argmin: centroids must be a list, not {t}"))?
    };
    items.iter().map(crate::floats_of).collect()
}

fn floats(xs: &Array) -> Vec<FLOAT> {
    xs.iter().map(crate::number).collect()
}

fn index(k: usize) -> Fallible<INT> {
    INT::try_from(k).map_err(|_| "centroid_argmin: too many centroids".into())
}
