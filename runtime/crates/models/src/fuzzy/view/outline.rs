//! The curve a term draws over its input's values: the corners of its
//! membership function, a step as two points at one value, a smooth curve
//! sampled. Every degree comes from `Shape::degree`, as a run computes it.

use super::super::shape::Shape;

/// Points a smooth curve (or a combination of terms) is sampled at.
const SAMPLES: u32 = 48;
/// Degrees closer than this are one point, not a step.
const SAME: f64 = 1e-4;

/// The degree of every term at `x`, in order (a term may read earlier ones).
pub(super) fn degrees(shapes: &[Shape], x: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let degree = shape.degree(x, &out);
        out.push(degree);
    }
    out
}

/// The values where the curve of term `term` may turn or step.
fn corners(shapes: &[Shape], term: usize) -> Vec<f64> {
    match &shapes[term] {
        Shape::Triangle(a, b, c) => vec![*a, *b, *c],
        Shape::Trapezoid(a, b, c, d) => vec![*a, *b, *c, *d],
        Shape::Singleton(x) | Shape::Compare(_, x) => vec![*x],
        Shape::ShoulderLeft(a, b) | Shape::ShoulderRight(a, b) => vec![*a, *b],
        Shape::Points { points, .. } => points.iter().map(|p| p.0).collect(),
        Shape::Gaussian(mean, sigma) => vec![mean - 3.0 * sigma, *mean, mean + 3.0 * sigma],
        Shape::Direct => vec![0.0, 1.0],
        Shape::OneOf(set) => set.clone(),
        Shape::Not(e) => corners(shapes, *e),
        Shape::AnyOf(es) | Shape::AllOf(es) => {
            es.iter().flat_map(|e| corners(shapes, *e)).collect()
        }
    }
}

/// True when the curve between two corners is no straight line.
fn bends(shapes: &[Shape], t: usize) -> bool {
    match &shapes[t] {
        Shape::Gaussian(..) | Shape::AnyOf(_) | Shape::AllOf(_) => true,
        Shape::Not(e) => bends(shapes, *e),
        _ => false,
    }
}

/// The span the terms of a variable without a range are drawn over: from
/// the lowest to the highest corner, a tenth more on each side; a variable
/// whose value is itself the degree (a yes/no check) spans 0 to 1.
pub(super) fn span(shapes: &[Shape]) -> Option<(f64, f64)> {
    let own = |s: &Shape| {
        !matches!(
            s,
            Shape::Direct | Shape::Not(_) | Shape::AnyOf(_) | Shape::AllOf(_)
        )
    };
    if !shapes.iter().any(own) {
        return Some((0.0, 1.0));
    }
    let all = (0..shapes.len()).flat_map(|t| corners(shapes, t));
    let (lo, hi) = all
        .filter(|x| x.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        });
    if !lo.is_finite() {
        return None;
    }
    let pad = if hi > lo { (hi - lo) / 10.0 } else { 1.0 };
    Some((lo - pad, hi + pad))
}

/// The curve of term `t` from `lo` to `hi` as `[value, degree]` points.
pub(super) fn curve(shapes: &[Shape], t: usize, lo: f64, hi: f64) -> Vec<[f64; 2]> {
    let mut xs = corners(shapes, t);
    if bends(shapes, t) {
        xs.extend((1..SAMPLES).map(|k| lo + (hi - lo) * f64::from(k) / f64::from(SAMPLES)));
    }
    xs.retain(|x| x.is_finite() && *x > lo && *x < hi);
    xs.extend([lo, hi]);
    xs.sort_by(f64::total_cmp);
    xs.dedup_by(|a, b| a.total_cmp(b).is_eq());
    let at = |x: f64| round(degrees(shapes, x)[t]);
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(xs.len() + 2);
    for (k, &x) in xs.iter().enumerate() {
        let here = at(x);
        // Just before and just after: a step shows as two points at one value.
        let before = (k > 0).then(|| at(x - (x - xs[k - 1]) * 1e-6));
        let after = xs.get(k + 1).map(|next| at(x + (next - x) * 1e-6));
        if let Some(before) = before.filter(|b| (b - here).abs() > SAME) {
            out.push([x, before]);
        }
        out.push([x, here]);
        if let Some(after) = after.filter(|a| (a - here).abs() > SAME) {
            out.push([x, after]);
        }
    }
    out
}

/// A degree to six places (what a view can show).
pub(super) fn round(degree: f64) -> f64 {
    (degree * 1e6).round() / 1e6
}
