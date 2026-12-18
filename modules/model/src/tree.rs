//! One regression tree of an `XGBoost` booster: the node arrays, the
//! walk for a row, and node covers and means for contributions.

use crate::document::{Float, Int, RawTree};

pub(crate) struct Tree {
    left: Vec<i32>,
    right: Vec<i32>,
    feature: Vec<usize>,
    /// Threshold for inner nodes, leaf value for leaves.
    value: Vec<f32>,
    default_left: Vec<bool>,
    /// Node cover (`sum_hessian`), for contributions.
    cover: Vec<f32>,
    /// Cover-weighted mean leaf value below each node.
    means: Vec<f32>,
    depth: usize,
}

impl Tree {
    /// Refuses layouts `XGBoost`'s predictor would read differently.
    fn check(&self, num_features: usize) -> Result<(), String> {
        for (node, &child) in self.left.iter().enumerate() {
            if child == -1 {
                continue;
            }
            if self.feature[node] >= num_features {
                return Err(format!("split feature {} out of range", self.feature[node]));
            }
            // The predictor takes left + 1 as the right child.
            if self.right[node] != child + 1 {
                return Err(format!("node {node}: right child must be left child + 1"));
            }
        }
        Ok(())
    }

    /// The child a value goes to; NaN takes the default branch.
    pub(crate) fn next(&self, node: usize, x: f32) -> usize {
        let go_left = if x.is_nan() {
            self.default_left[node]
        } else {
            x < self.value[node]
        };
        if go_left {
            self.left(node)
        } else {
            self.right(node)
        }
    }

    pub(crate) fn nodes(&self) -> usize {
        self.left.len()
    }

    pub(crate) fn default_left(&self, node: usize) -> bool {
        self.default_left[node]
    }

    pub(crate) fn is_leaf(&self, node: usize) -> bool {
        self.left[node] == -1
    }

    pub(crate) fn left(&self, node: usize) -> usize {
        usize::try_from(self.left[node]).unwrap_or(0)
    }

    pub(crate) fn right(&self, node: usize) -> usize {
        usize::try_from(self.right[node]).unwrap_or(0)
    }

    pub(crate) fn feature(&self, node: usize) -> usize {
        self.feature[node]
    }

    pub(crate) fn value(&self, node: usize) -> f32 {
        self.value[node]
    }

    pub(crate) fn cover(&self, node: usize) -> f32 {
        self.cover[node]
    }

    pub(crate) fn mean_values(&self) -> &[f32] {
        &self.means
    }

    /// True when every node has its cover (needed for contributions).
    pub(crate) fn has_covers(&self) -> bool {
        self.cover.len() == self.left.len()
    }

    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    /// Mean values (`f32`, as `XGBoost` fills them) and the depth below `node`.
    /// `XGBoost`'s `mean += right * cover` is compiled to a fused
    /// multiply-add on arm64; with it the Saabas contributions are
    /// bit-identical to `XGBoost` 3.4.1 there (not checked on x86-64).
    fn fill(&mut self, node: usize) -> usize {
        if self.is_leaf(node) {
            self.means[node] = self.value[node];
            return 0;
        }
        let (l, r) = (self.left(node), self.right(node));
        let depth = self.fill(l).max(self.fill(r)) + 1;
        let mean = self.means[r].mul_add(self.cover[r], self.means[l] * self.cover[l]);
        self.means[node] = mean / self.cover[node];
        depth
    }
}

/// Integers of a node array; anything else (or a value out of range) is refused.
fn ints<T: TryFrom<i64>>(v: Option<Vec<Int>>, what: &str) -> Result<Vec<T>, String> {
    v.ok_or_else(|| format!("{what} must be a list"))?
        .into_iter()
        .map(|x| {
            x.0.and_then(|i| T::try_from(i).ok())
                .ok_or_else(|| format!("bad {what}"))
        })
        .collect()
}

pub(crate) fn parse_tree(tree: RawTree, num_features: usize) -> Result<Tree, String> {
    if (tree.split_type.as_deref()).is_some_and(|s| s.iter().any(|t| t.0 != Some(0))) {
        return Err("categorical splits are not supported".into());
    }
    let floats = |v: Option<Vec<Float>>| v.map(|v| v.into_iter().map(|f| f.0).collect::<Vec<_>>());
    let mut parsed = Tree {
        left: ints(tree.left_children, "left_children")?,
        right: ints(tree.right_children, "right_children")?,
        feature: ints(tree.split_indices, "split_indices")?,
        value: floats(tree.split_conditions).ok_or("split_conditions missing")?,
        default_left: (tree.default_left.ok_or("default_left missing")?)
            .into_iter()
            .map(|f| f.0)
            .collect(),
        cover: floats(tree.sum_hessian).unwrap_or_default(),
        means: Vec::new(),
        depth: 0,
    };
    parsed.check(num_features)?;
    parsed.means = vec![0.0; parsed.left.len()];
    if parsed.cover.len() == parsed.left.len() && !parsed.left.is_empty() {
        parsed.depth = parsed.fill(0);
    }
    Ok(parsed)
}
