//! All trees of a booster in one array of nodes, for evaluation. The trees of
//! a large ensemble do not fit the caches, so every request loads them from
//! memory: 8-byte nodes when the booster fits them (half the bytes, measured
//! 0.73-1.09 ms -> 0.52-0.58 ms for three boosters of about 7100 trees with a
//! cold cache), else 16-byte nodes. Both make the comparisons of `XGBoost`'s
//! predictor (as `Tree::next`), so the same results.
//!
//! Trees are walked in groups of `LANES` side by side, each group for as many
//! steps as its deepest tree: a leaf steps to itself, so a step has no branch
//! on "leaf or not" and the next node is computed, not branched to. The row
//! is read as given (`f64` cast to `f32` per visit, as `XGBoost` casts the
//! row): nothing is allocated per evaluation.

mod compact;
mod wide;

use crate::tree::Tree;

/// Trees walked side by side: their node loads overlap instead of waiting for
/// one another (the trees come from memory, not the caches). Measured with
/// `benchmarks --bench margin` (3 x 2400 trees): 4 lanes 99.6 µs per row,
/// 8 85.8, 16 59.4, 24 52.7, 32 52.4.
const LANES: usize = 32;

pub(crate) struct Flat {
    layout: Layout,
    /// Steps from the root to the deepest leaf, per group of `LANES` trees.
    depths: Vec<u16>,
}

enum Layout {
    Compact(compact::Compact),
    Wide(wide::Wide),
}

impl Flat {
    pub(crate) fn of(trees: &[Tree]) -> Result<Self, String> {
        let layout = compact::Compact::of(trees)
            .map(Layout::Compact)
            .or_else(|_| wide::Wide::of(trees).map(Layout::Wide))?;
        let depths = trees
            .chunks(LANES)
            .map(|group| group.iter().map(depth).max().unwrap_or(0))
            .map(|d| u16::try_from(d).map_err(|_| "tree too deep for flat evaluation"))
            .collect::<Result<_, _>>()?;
        Ok(Self { layout, depths })
    }

    /// `start` plus the leaves of the first `trees` trees for `row`, added in
    /// tree order (so the same `f32` sum as one tree after another).
    pub(crate) fn sum(&self, trees: usize, row: &[f64], start: f32) -> f32 {
        match &self.layout {
            Layout::Compact(c) => sum(c, &self.depths, trees, row, start),
            Layout::Wide(w) => sum(w, &self.depths, trees, row, start),
        }
    }
}

/// One node layout: where a tree starts, the next node, a leaf's value.
trait Walk {
    fn root(&self, tree: usize) -> usize;
    /// The child `row` goes to; a leaf returns itself.
    fn step(&self, at: usize, row: &[f64]) -> usize;
    fn value(&self, at: usize) -> f32;
}

fn sum<W: Walk>(walk: &W, depths: &[u16], trees: usize, row: &[f64], mut total: f32) -> f32 {
    for (group, &depth) in depths.iter().enumerate() {
        let first = group * LANES;
        if first >= trees {
            break;
        }
        let lanes = LANES.min(trees - first);
        let mut at = [0_usize; LANES];
        for (lane, a) in at[..lanes].iter_mut().enumerate() {
            *a = walk.root(first + lane);
        }
        for _ in 0..depth {
            for a in &mut at[..lanes] {
                *a = walk.step(*a, row);
            }
        }
        for &a in &at[..lanes] {
            total += walk.value(a);
        }
    }
    total
}

/// The value of feature `f` as the predictor compares it (`f32`); a feature
/// beyond the row is missing. Leaves read feature 0 and ignore it.
#[inline]
#[allow(clippy::cast_possible_truncation)]
fn feature(row: &[f64], f: usize) -> f32 {
    row.get(f).map_or(f32::NAN, |&x| x as f32)
}

/// Left when `x < threshold`; NaN (never less) goes along the default branch.
#[inline]
fn goes_left(x: f32, threshold: f32, default_left: bool) -> bool {
    (x < threshold) | (x.is_nan() & default_left)
}

/// Steps from the root to the deepest leaf.
fn depth(tree: &Tree) -> usize {
    let mut deepest = 0;
    let mut open = vec![(0_usize, 0_usize)];
    while let Some((node, d)) = open.pop() {
        if node >= tree.nodes() || tree.is_leaf(node) {
            deepest = deepest.max(d);
        } else {
            open.push((tree.left(node), d + 1));
            open.push((tree.right(node), d + 1));
        }
    }
    deepest
}
