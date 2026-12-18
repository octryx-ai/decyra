//! `TreeSHAP` feature contributions, computed the way `XGBoost`'s CPU predictor
//! does (`pred_contribs`): path weights in `f32`, node means weighted by
//! cover (`sum_hessian`), missing values along the default branch. The last
//! entry is the bias: every tree's mean value plus the base margin.

use crate::tree::Tree;

#[derive(Clone, Copy, Default)]
struct Element {
    feature: i64,
    zero: f32,
    one: f32,
    weight: f32,
}

#[allow(clippy::cast_precision_loss)]
fn extend(path: &mut [Element], depth: usize, zero: f32, one: f32, feature: i64) {
    path[depth] = Element {
        feature,
        zero,
        one,
        weight: if depth == 0 { 1.0 } else { 0.0 },
    };
    let d = (depth + 1) as f32;
    for i in (0..depth).rev() {
        path[i + 1].weight += one * path[i].weight * (i + 1) as f32 / d;
        path[i].weight = zero * path[i].weight * (depth - i) as f32 / d;
    }
}

#[allow(clippy::cast_precision_loss)]
fn unwind(path: &mut [Element], depth: usize, index: usize) {
    let (one, zero) = (path[index].one, path[index].zero);
    let d = (depth + 1) as f32;
    let mut next = path[depth].weight;
    for i in (0..depth).rev() {
        if one == 0.0 {
            path[i].weight = path[i].weight * d / (zero * (depth - i) as f32);
        } else {
            let tmp = path[i].weight;
            path[i].weight = next * d / ((i + 1) as f32 * one);
            next = tmp - path[i].weight * zero * (depth - i) as f32 / d;
        }
    }
    for i in index..depth {
        path[i].feature = path[i + 1].feature;
        path[i].zero = path[i + 1].zero;
        path[i].one = path[i + 1].one;
    }
}

#[allow(clippy::cast_precision_loss)]
fn unwound_sum(path: &[Element], depth: usize, index: usize) -> f32 {
    let (one, zero) = (path[index].one, path[index].zero);
    let d = (depth + 1) as f32;
    let mut next = path[depth].weight;
    let mut total = 0.0_f32;
    for i in (0..depth).rev() {
        if one != 0.0 {
            let tmp = next * d / ((i + 1) as f32 * one);
            total += tmp;
            next = path[i].weight - tmp * zero * ((depth - i) as f32 / d);
        } else if zero != 0.0 {
            total += (path[i].weight / zero) / ((depth - i) as f32 / d);
        }
    }
    total
}

/// One tree's contributions added to `phi` (bias in the last slot).
pub(crate) fn tree_shap(tree: &Tree, row: &[f32], phi: &mut [f32]) {
    let means = tree.mean_values();
    let bias = phi.len() - 1;
    phi[bias] += means[0];
    let max_depth = tree.depth() + 2;
    let mut paths = vec![Element::default(); max_depth * (max_depth + 1) / 2];
    let start = Start {
        node: 0,
        depth: 0,
        offset: 0,
        zero: 1.0,
        one: 1.0,
        feature: -1,
    };
    recurse(tree, row, phi, &mut paths, start);
}

#[derive(Clone, Copy)]
struct Start {
    node: usize,
    depth: usize,
    /// Where the parent's path begins in the shared buffer.
    offset: usize,
    zero: f32,
    one: f32,
    feature: i64,
}

fn recurse(tree: &Tree, row: &[f32], phi: &mut [f32], paths: &mut [Element], at: Start) {
    let own = at.offset + at.depth + 1;
    paths.copy_within(at.offset..own, own);
    let mut depth = at.depth;
    let path = &mut paths[own..];
    extend(path, depth, at.zero, at.one, at.feature);
    if tree.is_leaf(at.node) {
        add_leaf(path, depth, tree.value(at.node), phi);
        return;
    }
    let split = tree.feature(at.node);
    let hot = tree.next(at.node, row[split]);
    let cold = if hot == tree.left(at.node) {
        tree.right(at.node)
    } else {
        tree.left(at.node)
    };
    let cover = tree.cover(at.node);
    let (hot_zero, cold_zero) = (tree.cover(hot) / cover, tree.cover(cold) / cover);
    let (mut incoming_zero, mut incoming_one) = (1.0_f32, 1.0_f32);
    let split_feature = i64::try_from(split).unwrap_or(-1);
    if let Some(index) = (0..=depth).find(|&i| path[i].feature == split_feature) {
        incoming_zero = path[index].zero;
        incoming_one = path[index].one;
        unwind(path, depth, index);
        depth -= 1;
    }
    let child = |node, zero, one| Start {
        node,
        depth: depth + 1,
        offset: own,
        zero,
        one,
        feature: split_feature,
    };
    let (hot, cold) = (
        child(hot, hot_zero * incoming_zero, incoming_one),
        child(cold, cold_zero * incoming_zero, 0.0),
    );
    recurse(tree, row, phi, paths, hot);
    recurse(tree, row, phi, paths, cold);
}

/// A leaf's share for every feature on the path.
fn add_leaf(path: &[Element], depth: usize, leaf: f32, phi: &mut [f32]) {
    for i in 1..=depth {
        let w = unwound_sum(path, depth, i);
        let el = path[i];
        phi[usize::try_from(el.feature).unwrap_or(0)] += w * (el.one - el.zero) * leaf;
    }
}
