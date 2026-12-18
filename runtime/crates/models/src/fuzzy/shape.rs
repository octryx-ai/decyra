//! Membership functions: the degree of a crisp value in a term, and the
//! peak a term stands for in a weighted average.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Triangle(f64, f64, f64),
    Trapezoid(f64, f64, f64, f64),
    Singleton(f64),
    /// 1 up to `a`, falling to 0 at `b`.
    ShoulderLeft(f64, f64),
    /// 0 up to `a`, rising to 1 at `b`.
    ShoulderRight(f64, f64),
    Gaussian(f64, f64),
    /// Piecewise linear through the points, flat beyond the first and
    /// last; on a vertical step the later point counts (right-continuous)
    /// unless `left`.
    Points {
        points: Vec<(f64, f64)>,
        left: bool,
    },
    /// 1 when `x <op> value`, else 0.
    Compare(Cmp, f64),
    /// 1 when `x` is one of these category indices.
    OneOf(Vec<f64>),
    /// `1 - μ` of an earlier term of the same variable.
    Not(usize),
    /// Max / min of earlier terms of the same variable.
    AnyOf(Vec<usize>),
    AllOf(Vec<usize>),
    /// The value itself, clamped to [0, 1].
    Direct,
}

impl Shape {
    /// The degree of `x` (not NaN) in this term, in [0, 1]; `earlier` are
    /// the degrees of the variable's terms computed so far.
    // The parameters' usual names; a singleton and `eq` hit only exactly.
    #[allow(clippy::many_single_char_names, clippy::float_cmp)]
    pub fn degree(&self, x: f64, earlier: &[f64]) -> f64 {
        let flag = |hit: bool| f64::from(u8::from(hit));
        match *self {
            Self::Triangle(a, b, c) => rise(x, a, b).min(fall(x, b, c)),
            Self::Trapezoid(a, b, c, d) => rise(x, a, b).min(fall(x, c, d)),
            Self::Singleton(at) => flag(x == at),
            Self::ShoulderLeft(a, b) => fall(x, a, b),
            Self::ShoulderRight(a, b) => rise(x, a, b),
            Self::Gaussian(m, s) => (-((x - m) * (x - m)) / (2.0 * s * s)).exp(),
            Self::Points { ref points, left } => linear(points, x, left),
            Self::Compare(op, v) => flag(match op {
                Cmp::Eq => x == v,
                Cmp::Ge => x >= v,
                Cmp::Gt => x > v,
                Cmp::Le => x <= v,
                Cmp::Lt => x < v,
            }),
            Self::OneOf(ref set) => flag(set.contains(&x)),
            Self::Not(t) => 1.0 - earlier[t],
            Self::AnyOf(ref ts) => ts.iter().map(|&t| earlier[t]).fold(0.0, f64::max),
            Self::AllOf(ref ts) => ts.iter().map(|&t| earlier[t]).fold(1.0, f64::min),
            Self::Direct => x.clamp(0.0, 1.0),
        }
    }

    /// The value the term stands for in a weighted average: the middle of
    /// its core (where the degree is 1, or highest), cut to the range.
    pub fn peak(&self, lo: f64, hi: f64) -> f64 {
        let middle = |a: f64, b: f64| f64::midpoint(a.max(lo), b.min(hi));
        match *self {
            Self::Triangle(_, b, _) => b,
            Self::Trapezoid(_, b, c, _) => middle(b, c),
            Self::Singleton(x) | Self::Gaussian(x, _) => x,
            Self::ShoulderLeft(a, _) => middle(lo, a),
            Self::ShoulderRight(_, b) => middle(b, hi),
            Self::Points { ref points, .. } => {
                let top = points.iter().map(|&(_, y)| y).fold(0.0, f64::max);
                let at = |&&(_, y): &&(f64, f64)| y >= top;
                let first = points.iter().find(at).map_or(lo, |&(x, _)| x);
                let last = points.iter().rev().find(at).map_or(first, |&(x, _)| x);
                middle(first, last)
            }
            _ => f64::NAN,
        }
    }

    pub fn is_singleton(&self) -> bool {
        matches!(self, Self::Singleton(_))
    }

    /// True for the shapes an output term may have (a set over the range).
    pub fn is_set(&self) -> bool {
        matches!(
            self,
            Self::Triangle(..)
                | Self::Trapezoid(..)
                | Self::Singleton(_)
                | Self::ShoulderLeft(..)
                | Self::ShoulderRight(..)
                | Self::Gaussian(..)
                | Self::Points { .. }
        )
    }

    /// The earlier terms this one reads.
    pub fn reads(&self) -> &[usize] {
        match self {
            Self::Not(t) => std::slice::from_ref(t),
            Self::AnyOf(ts) | Self::AllOf(ts) => ts,
            _ => &[],
        }
    }
}

/// 0 up to `a`, 1 from `b`, linear between; a vertical edge when `a == b`.
fn rise(x: f64, a: f64, b: f64) -> f64 {
    if x >= b {
        1.0
    } else if x <= a {
        0.0
    } else {
        (x - a) / (b - a)
    }
}

/// 1 up to `a`, 0 from `b`, linear between; a vertical edge when `a == b`.
fn fall(x: f64, a: f64, b: f64) -> f64 {
    if x <= a {
        1.0
    } else if x >= b {
        0.0
    } else {
        (b - x) / (b - a)
    }
}

/// Points with non-decreasing x; at an x two points share, the later
/// (`left`: the earlier) one gives the degree.
fn linear(p: &[(f64, f64)], x: f64, left: bool) -> f64 {
    let (first, last) = (p[0], p[p.len() - 1]);
    if x < first.0 {
        return first.1;
    }
    if x > last.0 {
        return last.1;
    }
    // The segment [p[i-1], p[i]) holding x: p[i-1].x ≤ x < p[i].x (right),
    // or p[i-1].x < x ≤ p[i].x (left).
    let i = if left {
        p.partition_point(|&(px, _)| px < x)
    } else {
        p.partition_point(|&(px, _)| px <= x)
    };
    if !left && i == p.len() {
        return last.1;
    }
    if left && i == 0 {
        return first.1;
    }
    let ((x0, y0), (x1, y1)) = (p[i - 1], p[i]);
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}
