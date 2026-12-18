//! Sums as Python's `math.fsum` gives them: the exact sum of the values,
//! rounded once (Shewchuk's partials, half-even correction at the end).

/// The correctly rounded sum; a NaN or infinity makes it their plain sum
/// (`inf - inf` is NaN, where Python raises).
pub fn fsum(xs: impl Iterator<Item = f64>) -> f64 {
    let mut partials: Vec<f64> = Vec::new();
    let mut special = 0.0_f64;
    let mut any_special = false;
    for x in xs {
        if !x.is_finite() {
            special += x;
            any_special = true;
            continue;
        }
        add(&mut partials, x);
    }
    if any_special {
        return special;
    }
    round(&partials)
}

/// Adds `x` to the non-overlapping partials (ascending magnitude).
fn add(partials: &mut Vec<f64>, mut x: f64) {
    let mut i = 0;
    for k in 0..partials.len() {
        let mut y = partials[k];
        if x.abs() < y.abs() {
            std::mem::swap(&mut x, &mut y);
        }
        let hi = x + y;
        let lo = y - (hi - x);
        if lo != 0.0 {
            partials[i] = lo;
            i += 1;
        }
        x = hi;
    }
    partials.truncate(i);
    partials.push(x);
}

/// The partials' sum rounded once, as `math_fsum` of `CPython` ends.
#[allow(clippy::float_cmp)] // exact by design
fn round(p: &[f64]) -> f64 {
    let Some((&top, rest)) = p.split_last() else {
        return 0.0;
    };
    let (mut hi, mut lo, mut n) = (top, 0.0_f64, rest.len());
    while n > 0 {
        let x = hi;
        n -= 1;
        let y = p[n];
        hi = x + y;
        lo = y - (hi - x);
        if lo != 0.0 {
            break;
        }
    }
    if n > 0 && ((lo < 0.0 && p[n - 1] < 0.0) || (lo > 0.0 && p[n - 1] > 0.0)) {
        let y = lo * 2.0;
        let x = hi + y;
        if y == x - hi {
            hi = x;
        }
    }
    hi
}

/// The standard deviation around the exact mean; 0 when there are too
/// few values.
#[allow(clippy::cast_precision_loss)]
pub fn stddev(xs: impl Iterator<Item = f64> + Clone, sample: bool) -> f64 {
    let k = xs.clone().count();
    let mean = fsum(xs.clone()) / k as f64;
    let dof = if sample { k.saturating_sub(1) } else { k };
    if dof == 0 {
        return 0.0;
    }
    (fsum(xs.map(|x| (x - mean) * (x - mean))) / dof as f64).sqrt()
}

#[cfg(test)]
mod tests {
    use super::fsum;

    #[test]
    fn exact_as_python() {
        // math.fsum([0.1] * 10) == 1.0; the naive sum is 0.9999999999999999.
        assert_eq!(fsum([0.1; 10].into_iter()).to_bits(), 1.0_f64.to_bits());
        // math.fsum([1e100, 1.0, -1e100, 1e-100, 1e50, -1.0, -1e50]) == 1e-100
        let xs = [1e100, 1.0, -1e100, 1e-100, 1e50, -1.0, -1e50];
        assert_eq!(fsum(xs.into_iter()).to_bits(), 1e-100_f64.to_bits());
        // math.fsum([1.0, 1e-16, 1e-16]) == 1.0000000000000002 (half-even fix-up)
        let got = fsum([1.0, 1e-16, 1e-16].into_iter());
        assert_eq!(got.to_bits(), 1.000_000_000_000_000_2_f64.to_bits());
        assert!(fsum([1.0, f64::NAN].into_iter()).is_nan());
        assert_eq!(fsum(std::iter::empty()).to_bits(), 0.0_f64.to_bits());
    }
}
