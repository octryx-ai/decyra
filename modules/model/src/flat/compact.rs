//! 8-byte nodes: the feature (< 2^16), the default direction and the distance
//! to the left child (< 2^15) packed into one word next to the value.

use crate::tree::Tree;

/// Room in the packed word: the feature in the low 16 bits, the default
/// direction in bit 16, the distance to the left child in the high 15 bits
/// (0 for a leaf; children follow their parent in `XGBoost`'s layout).
const FEATURES: usize = 1 << 16;
const DISTANCE: usize = 1 << 15;
const DEFAULT_LEFT: u32 = 1 << 16;

#[derive(Clone, Copy)]
struct Node {
    /// Threshold for inner nodes, leaf value for leaves.
    value: f32,
    packed: u32,
}

pub(crate) struct Compact {
    nodes: Vec<Node>,
    roots: Vec<u32>,
}

impl Compact {
    pub(crate) fn of(trees: &[Tree]) -> Result<Self, String> {
        let mut nodes = Vec::with_capacity(trees.iter().map(Tree::nodes).sum());
        let mut roots = Vec::with_capacity(trees.len());
        for tree in trees {
            roots.push(
                u32::try_from(nodes.len()).map_err(|_| "booster too large for 8-byte nodes")?,
            );
            for n in 0..tree.nodes() {
                nodes.push(pack(tree, n)?);
            }
        }
        Ok(Self { nodes, roots })
    }
}

impl super::Walk for Compact {
    fn root(&self, tree: usize) -> usize {
        self.roots[tree] as usize
    }

    /// Left when `value < threshold`, NaN along the default branch; a leaf
    /// (distance 0) stays where it is.
    #[inline]
    fn step(&self, at: usize, row: &[f64]) -> usize {
        let node = self.nodes[at];
        let distance = (node.packed >> 17) as usize;
        let x = super::feature(row, (node.packed & 0xffff) as usize);
        let left = super::goes_left(x, node.value, node.packed & DEFAULT_LEFT != 0);
        at + distance + (usize::from(!left) & usize::from(distance != 0))
    }

    fn value(&self, at: usize) -> f32 {
        self.nodes[at].value
    }
}

fn pack(tree: &Tree, n: usize) -> Result<Node, String> {
    if tree.is_leaf(n) {
        return Ok(Node {
            value: tree.value(n),
            packed: 0,
        });
    }
    let feature = tree.feature(n);
    let distance = tree
        .left(n)
        .checked_sub(n)
        .filter(|&d| d > 0 && d < DISTANCE);
    let (Some(distance), true) = (distance, feature < FEATURES) else {
        return Err(format!(
            "node {n}: feature {feature} or child distance beyond the evaluator's {FEATURES} features / {DISTANCE} nodes"
        ));
    };
    let default = if tree.default_left(n) {
        DEFAULT_LEFT
    } else {
        0
    };
    // Both fit: feature < 2^16, distance < 2^15.
    #[allow(clippy::cast_possible_truncation)]
    let packed = feature as u32 | default | (distance as u32) << 17;
    Ok(Node {
        value: tree.value(n),
        packed,
    })
}
