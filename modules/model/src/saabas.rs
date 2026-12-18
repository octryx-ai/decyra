//! Saabas contributions, as `XGBoost` gives them with `pred_contribs` and
//! `approx_contribs`: along the decision path every split's feature gets
//! the change of the node mean (cover-weighted, `f32`) from parent to
//! child; the bias (last slot) gets the root mean. As in `XGBoost`, a
//! tree's contributions are summed per feature first and then added to the
//! total, so the `f32` sums are bit-identical.

use crate::tree::Tree;

/// One tree's contributions added to `phi` (bias in the last slot); `path`
/// is scratch space: feature and its sum within this tree.
pub(crate) fn tree_saabas(tree: &Tree, row: &[f32], phi: &mut [f32], path: &mut Vec<(usize, f32)>) {
    let means = tree.mean_values();
    let bias = phi.len() - 1;
    let mut value = means[0];
    phi[bias] += value;
    if tree.is_leaf(0) {
        return;
    }
    path.clear();
    let (mut node, mut split) = (0, 0);
    while !tree.is_leaf(node) {
        split = tree.feature(node);
        node = tree.next(node, row[split]);
        let next = means[node];
        add(path, split, next - value);
        value = next;
    }
    add(path, split, tree.value(node) - value);
    for &(feature, sum) in path.iter() {
        phi[feature] += sum;
    }
}

/// `delta` onto the tree's sum for `feature`, which starts at zero.
fn add(path: &mut Vec<(usize, f32)>, feature: usize, delta: f32) {
    match path.iter_mut().find(|(f, _)| *f == feature) {
        Some((_, sum)) => *sum += delta,
        None => path.push((feature, 0.0 + delta)),
    }
}
