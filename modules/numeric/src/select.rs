//! numpy's generic `introselect` (`npysort/selection.cpp`, numpy 2.0), the
//! algorithm behind `np.partition` where no SIMD variant applies (ARM; x86
//! builds with AVX2/AVX-512 use another one). The element order it leaves
//! matters: a sum over the first `k` elements depends on it in float32.

/// numpy's order for floats: NaN after every number.
fn less(a: f64, b: f64) -> bool {
    a < b || (b.is_nan() && !a.is_nan())
}

/// `v` partitioned in place so that `v[kth]` is the element a sort would put
/// there, smaller ones before it and larger ones after it.
pub fn partition(v: &mut [f64], kth: usize) {
    introselect(v, kth);
}

fn introselect(v: &mut [f64], kth: usize) {
    let num = v.len();
    if kth < 3 {
        dumb_select(v, kth);
        return;
    }
    if kth == num - 1 {
        let mut max = 0;
        for k in 1..num {
            if !less(v[k], v[max]) {
                max = k;
            }
        }
        v.swap(kth, max);
        return;
    }
    let (mut low, mut high) = (0, num - 1);
    let mut depth_limit = 2 * i64::from(usize::BITS - 1 - num.leading_zeros());
    while low + 1 < high {
        let (ll, hh) = pivot_step(v, low, high, depth_limit > 0);
        depth_limit -= 1;
        if hh >= kth {
            high = hh - 1;
        }
        if hh <= kth {
            low = ll;
        }
    }
    if high == low + 1 && less(v[high], v[low]) {
        v.swap(high, low);
    }
}

/// One partition of v[low..=high] around a pivot (median of three, or the
/// median of medians once the depth limit is used up); the pivot ends at hh.
fn pivot_step(v: &mut [f64], low: usize, high: usize, median3: bool) -> (usize, usize) {
    let (mut ll, mut hh) = (low + 1, high);
    if median3 || hh - ll < 5 {
        median3_swap(v, low, low + (high - low) / 2, high);
    } else {
        let mid = ll + median_of_median5(&mut v[ll..hh]);
        v.swap(mid, low);
        ll -= 1;
        hh += 1;
    }
    let (ll, hh) = unguarded_partition(v, v[low], ll, hh);
    v.swap(low, hh);
    (ll, hh)
}

/// O(n·kth) selection for a very small `kth`.
fn dumb_select(v: &mut [f64], kth: usize) {
    for i in 0..=kth {
        let mut min = i;
        for k in i + 1..v.len() {
            if less(v[k], v[min]) {
                min = k;
            }
        }
        v.swap(i, min);
    }
}

/// Median of low, mid and high to `low`, the smallest of them to `low + 1`.
fn median3_swap(v: &mut [f64], low: usize, mid: usize, high: usize) {
    if less(v[high], v[mid]) {
        v.swap(high, mid);
    }
    if less(v[high], v[low]) {
        v.swap(high, low);
    }
    if less(v[low], v[mid]) {
        v.swap(low, mid);
    }
    v.swap(mid, low + 1);
}

/// Hoare partition around `pivot` without bound checks (the median of three
/// guards both ends); the final (ll, hh).
fn unguarded_partition(v: &mut [f64], pivot: f64, mut ll: usize, mut hh: usize) -> (usize, usize) {
    loop {
        ll += 1;
        while less(v[ll], pivot) {
            ll += 1;
        }
        hh -= 1;
        while less(pivot, v[hh]) {
            hh -= 1;
        }
        if hh < ll {
            return (ll, hh);
        }
        v.swap(ll, hh);
    }
}

/// Medians of groups of five to the front, then their median; its index.
fn median_of_median5(v: &mut [f64]) -> usize {
    let nmed = v.len() / 5;
    for i in 0..nmed {
        let m = median5(&mut v[i * 5..i * 5 + 5]);
        v.swap(i * 5 + m, i);
    }
    if nmed > 2 {
        introselect(&mut v[..nmed], nmed / 2);
    }
    nmed / 2
}

/// Index of the median of five, after numpy's swaps.
fn median5(v: &mut [f64]) -> usize {
    for (a, b) in [(1, 0), (4, 3), (3, 0), (4, 1), (2, 1)] {
        if less(v[a], v[b]) {
            v.swap(a, b);
        }
    }
    if less(v[3], v[2]) {
        if less(v[3], v[1]) { 1 } else { 3 }
    } else {
        2
    }
}
