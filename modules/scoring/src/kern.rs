//! numpy's arithmetic on plain floats, operation for operation as numpy
//! (and the platform's script functions, modules `numeric` and `stats`)
//! compute it, so results are bit-identical. Math calls the platform libm.

pub(crate) use decyra_module_numeric::np_sum as sum;
pub(crate) use decyra_module_numeric::np_sum_f32 as sum_f32;
pub(crate) use decyra_module_numeric::select::partition;

/// The nearest float32, kept as f64.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn f32r(x: f64) -> f64 {
    f64::from(x as f32)
}

/// The largest finite float32.
pub(crate) const F32_MAX: f64 = 3.402_823_466_385_288_6e38;

/// `np.minimum`: NaN in either argument gives NaN.
pub(crate) fn minimum(a: f64, b: f64) -> f64 {
    if a <= b || a.is_nan() { a } else { b }
}

/// `np.maximum`: NaN in either argument gives NaN.
pub(crate) fn maximum(a: f64, b: f64) -> f64 {
    if a >= b || a.is_nan() { a } else { b }
}

/// `np.clip` with scalar bounds: NaN stays NaN.
pub(crate) fn clip(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    let low = if x > lo { x } else { lo };
    if low < hi { low } else { hi }
}

/// `np.nan_to_num(x)`: NaN 0, infinities the largest finite floats.
pub(crate) fn nan_to_num(x: f64) -> f64 {
    if x.is_nan() {
        0.0
    } else if x == f64::INFINITY {
        f64::MAX
    } else if x == f64::NEG_INFINITY {
        f64::MIN
    } else {
        x
    }
}

/// Products added in order, without fused multiply-add.
pub(crate) fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).fold(0.0, |s, (x, y)| s + x * y)
}

/// 1 or 0 of a condition.
pub(crate) fn flag(c: bool) -> f64 {
    if c { 1.0 } else { 0.0 }
}

/// The mean of the `k` largest values as numpy computes it from
/// `np.partition(-s, k - 1)[:k]` (the order introselect leaves matters for
/// the float32 sum); all values when there are at most `k`.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn top_mean_f32(s: &[f64], k: usize) -> f64 {
    if s.len() <= k || k == 0 {
        return f32r(sum_f32(s) / s.len() as f64);
    }
    let mut negated: Vec<f64> = s.iter().map(|v| v * -1.0).collect();
    partition(&mut negated, k - 1);
    let first: Vec<f64> = negated[..k].iter().map(|v| v * -1.0).collect();
    f32r(sum_f32(&first) / k as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numpy_edge_cases() {
        assert!(minimum(f64::NAN, 1.0).is_nan() && minimum(1.0, f64::NAN).is_nan());
        assert!(clip(f64::NAN, 0.0, 1.0).is_nan());
        assert_eq!(nan_to_num(f64::INFINITY), f64::MAX);
        assert_eq!(top_mean_f32(&[1.0, 5.0, 3.0], 2), 4.0);
        assert_eq!(top_mean_f32(&[1.0, 5.0], 2), 3.0);
    }
}
