//! Output variables: the precomputed grid of their terms, aggregation of
//! the implied sets, and defuzzification to one crisp value.

use super::config::{
    Aggregation, Combine, Defuzzify, Implication, ListOrder, NumberType, OutputVar, Rounding,
};
use super::plan::OutVar;
use super::term;
use super::value::TermData;
use super::vars::range;

/// The most grid points of an output.
const MAX_RESOLUTION: usize = 100_000;

/// Compiles an output variable whose activations start at `offset` and
/// whose values at `slot`.
pub fn output(o: &OutputVar, offset: usize, slot: usize) -> Result<OutVar, String> {
    let listed = o.threshold != 0.0 || o.order != ListOrder::Index;
    let extra = o.data.is_some() || o.degrees_as.is_some();
    if (listed || extra) && o.defuzzify != Defuzzify::List {
        return Err("`threshold`, `order`, `data` and `degreesAs` need `defuzzify: list`".into());
    }
    clamp(o)?;
    if o.defuzzify.is_degrees() {
        return degrees(o, offset, slot);
    }
    if (o.scale - 1.0).abs() > 0.0 || o.combine != Combine::Max {
        return Err("`scale` and `combine` need `defuzzify: degrees`".into());
    }
    let (lo, hi) = range(o.range.ok_or("needs `range`")?)?;
    let (names, shapes) = term::shapes(&o.terms, None)?;
    if o.default.is_some_and(|d| !d.is_finite()) {
        return Err("default must be a finite number".into());
    }
    if let Some(t) = shapes.iter().position(|s| !s.is_set()) {
        return Err(format!("term '{}': not a set over the range", names[t]));
    }
    let grid_method = o.defuzzify != Defuzzify::WeightedAverage;
    if grid_method && shapes.iter().any(super::shape::Shape::is_singleton) {
        return Err("singleton terms need `defuzzify: weightedAverage`".into());
    }
    if grid_method && !(2..=MAX_RESOLUTION).contains(&o.resolution) {
        return Err(format!("resolution must be 2..={MAX_RESOLUTION}"));
    }
    let n = if grid_method { o.resolution } else { 0 };
    #[allow(clippy::cast_precision_loss)]
    let xs: Vec<f64> = (0..n)
        .map(|k| lo + (hi - lo) * (k as f64 / (n - 1) as f64))
        .collect();
    let grid = (shapes.iter())
        .flat_map(|s| xs.iter().map(|&x| s.degree(x, &[])))
        .collect();
    let mut var = bare(o, names, offset, slot);
    var.peaks = shapes.iter().map(|s| s.peak(lo, hi)).collect();
    (var.xs, var.grid) = (xs, grid);
    var.default = o.default.unwrap_or(f64::NAN);
    Ok(var)
}

/// `clamp` is `[min, max]` of finite numbers, min <= max.
fn clamp(o: &OutputVar) -> Result<(), String> {
    match o.clamp {
        Some([lo, hi]) if !(lo.is_finite() && hi.is_finite() && lo <= hi) => {
            Err("clamp is [min, max] with min <= max".into())
        }
        _ => Ok(()),
    }
}

/// A `degrees` output: term names only, a positive finite scale.
fn degrees(o: &OutputVar, offset: usize, slot: usize) -> Result<OutVar, String> {
    let names = term::names(&o.terms)?;
    if let Some(t) = o.terms.iter().find(|t| !term::is_bare(t)) {
        return Err(format!(
            "term '{}': a `degrees` output's terms are names only",
            t.name
        ));
    }
    if !(o.scale.is_finite() && o.scale > 0.0) {
        return Err("scale must be a positive number".into());
    }
    if !o.threshold.is_finite() {
        return Err("threshold must be a finite number".into());
    }
    if o.default.is_some() {
        return Err("a `degrees` output takes no default (nothing fired is 0)".into());
    }
    let data = (o.data.as_ref())
        .map(|d| TermData::new(d, &names))
        .transpose()?;
    let mut var = bare(o, names, offset, slot);
    var.data = data;
    var.degrees_as.clone_from(&o.degrees_as);
    Ok(var)
}

fn bare(o: &OutputVar, terms: Vec<String>, offset: usize, slot: usize) -> OutVar {
    OutVar {
        name: o.name.clone(),
        terms,
        offset,
        slot,
        method: o.defuzzify,
        xs: Vec::new(),
        grid: Vec::new(),
        peaks: Vec::new(),
        default: f64::NAN,
        scale: o.scale,
        rounding: o.rounding,
        kind: o.kind,
        clamp: o.clamp.map(|[lo, hi]| (lo, hi)),
        combine: o.combine,
        list: (o.defuzzify == Defuzzify::List)
            .then_some((o.threshold, o.order == ListOrder::Degree)),
        implication: Implication::Min,
        aggregation: Aggregation::Max,
        setters: Vec::new(),
        data: None,
        degrees_as: None,
    }
}

/// A term degree as a `degrees` output gives it: clamped to [0, 1],
/// scaled, then stored as the output's type.
pub fn scaled(o: &OutVar, a: f64) -> f64 {
    stored(o, a.clamp(0.0, 1.0) * o.scale)
}

/// `x` as the output stores it: rounded, an `int` without rounding
/// truncated, then moved into `clamp`. Missing (NaN) stays missing.
pub fn stored(o: &OutVar, x: f64) -> f64 {
    let how = match o.rounding {
        Rounding::None if o.kind == Some(NumberType::Int) => Rounding::Truncate,
        how => how,
    };
    let x = rounded(how, x);
    o.clamp
        .map_or(x, |(lo, hi)| if x.is_nan() { x } else { x.clamp(lo, hi) })
}

/// `x` rounded as asked (`round`: half away from zero, `halfEven`: to even).
pub fn rounded(how: Rounding, x: f64) -> f64 {
    match how {
        Rounding::None => x,
        Rounding::Round => x.round(),
        Rounding::HalfEven => x.round_ties_even(),
        Rounding::Floor => x.floor(),
        Rounding::Truncate => x.trunc(),
    }
}

/// `a` implied on the degree `m` of a term.
pub fn imply(how: Implication, a: f64, m: f64) -> f64 {
    match how {
        Implication::Min => a.min(m),
        Implication::Product => a * m,
    }
}

pub fn aggregate(how: Aggregation, acc: f64, x: f64) -> f64 {
    match how {
        Aggregation::Max => acc.max(x),
        Aggregation::Sum => acc + x,
    }
}

/// The aggregated set on the grid, from the terms' activations `acts`, or
/// (sum of min-implied rules, which no per-term activation gives) from
/// every fired `(term, degree)` pair.
pub fn aggregated(o: &OutVar, acts: &[f64], pairs: &[(u32, f64)], mu: &mut [f64]) {
    let n = o.xs.len();
    mu.fill(0.0);
    let mut add = |t: usize, a: f64| {
        let row = &o.grid[t * n..(t + 1) * n];
        for (m, &g) in mu.iter_mut().zip(row) {
            *m = aggregate(o.aggregation, *m, imply(o.implication, a, g));
        }
    };
    if per_rule(o) {
        let terms = o.offset..o.offset + o.terms.len();
        for &(t, a) in pairs.iter().filter(|(t, _)| terms.contains(&(*t as usize))) {
            add(t as usize - o.offset, a);
        }
    } else {
        for (t, &a) in acts.iter().enumerate().filter(|(_, a)| **a > 0.0) {
            add(t, a);
        }
    }
}

/// True when the output needs every fired rule, not one activation per term.
pub fn per_rule(o: &OutVar) -> bool {
    o.aggregation == Aggregation::Sum
        && o.implication == Implication::Min
        && o.method != Defuzzify::WeightedAverage
}

/// The crisp value of an aggregated set `mu` (or of the activations for the
/// weighted average); the default when nothing fired.
pub fn crisp(o: &OutVar, acts: &[f64], mu: &[f64]) -> f64 {
    let value = match o.method {
        Defuzzify::WeightedAverage => {
            let (num, den) =
                (acts.iter().zip(&o.peaks)).fold((0.0, 0.0), |(n, d), (&w, &p)| (n + w * p, d + w));
            if den > 0.0 { num / den } else { f64::NAN }
        }
        Defuzzify::Centroid => {
            let (num, den) =
                (mu.iter().zip(&o.xs)).fold((0.0, 0.0), |(n, d), (&m, &x)| (n + m * x, d + m));
            if den > 0.0 { num / den } else { f64::NAN }
        }
        Defuzzify::MeanOfMax | Defuzzify::Max => of_max(o, mu),
        Defuzzify::Degrees | Defuzzify::List => f64::NAN,
    };
    if value.is_nan() { o.default } else { value }
}

/// Mean (or first) of the grid points with the highest degree.
fn of_max(o: &OutVar, mu: &[f64]) -> f64 {
    let top = mu.iter().copied().fold(0.0, f64::max);
    if top <= 0.0 {
        return f64::NAN;
    }
    let mut at = (mu.iter().zip(&o.xs)).filter(|(m, _)| **m >= top);
    if o.method == Defuzzify::Max {
        return at.next().map_or(f64::NAN, |(_, &x)| x);
    }
    let (sum, count) = at.fold((0.0, 0.0), |(s, c), (_, &x)| (s + x, c + 1.0));
    sum / count
}
