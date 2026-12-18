//! 16-byte nodes, for boosters the 8-byte layout cannot hold (more than 2^16
//! features or a child 2^15 nodes or more after its parent).

use crate::tree::Tree;

#[derive(Clone, Copy)]
struct Node {
    /// Threshold for inner nodes, leaf value for leaves.
    value: f32,
    feature: u32,
    /// Absolute index of the left child (the right one follows it); a
    /// leaf's own index.
    left: u32,
    default_left: bool,
    leaf: bool,
}

pub(crate) struct Wide {
    nodes: Vec<Node>,
    roots: Vec<u32>,
}

impl Wide {
    pub(crate) fn of(trees: &[Tree]) -> Result<Self, String> {
        let too_large = || "booster too large for flat evaluation".to_string();
        let mut nodes = Vec::with_capacity(trees.iter().map(Tree::nodes).sum());
        let mut roots = Vec::with_capacity(trees.len());
        for tree in trees {
            let offset = nodes.len();
            roots.push(u32::try_from(offset).map_err(|_| too_large())?);
            for n in 0..tree.nodes() {
                let leaf = tree.is_leaf(n);
                let left = if leaf { n } else { tree.left(n) };
                let left = u32::try_from(offset + left).map_err(|_| too_large())?;
                nodes.push(Node {
                    value: tree.value(n),
                    feature: u32::try_from(tree.feature(n)).map_err(|_| too_large())?,
                    left,
                    default_left: tree.default_left(n),
                    leaf,
                });
            }
        }
        Ok(Self { nodes, roots })
    }
}

impl super::Walk for Wide {
    fn root(&self, tree: usize) -> usize {
        self.roots[tree] as usize
    }

    /// As `Tree::next`: left when `value < threshold`, NaN along the default
    /// branch; a leaf stays where it is.
    #[inline]
    fn step(&self, at: usize, row: &[f64]) -> usize {
        let node = self.nodes[at];
        let x = super::feature(row, node.feature as usize);
        let left = super::goes_left(x, node.value, node.default_left);
        node.left as usize + (usize::from(!left) & usize::from(!node.leaf))
    }

    fn value(&self, at: usize) -> f32 {
        self.nodes[at].value
    }
}
