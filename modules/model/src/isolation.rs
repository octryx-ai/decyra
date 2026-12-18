//! Isolation forests: scikit-learn's `IsolationForest`, exported with
//! `tools/export_isolation_forest.py`, scored as sklearn's `-score_samples`
//! bit for bit: inputs as `f32`, `x <= threshold` goes left, per tree the
//! path length `depth + c(leaf samples) - 1` added in tree order, then
//! `2^(-total / (trees * c(max_samples)))`. Higher = more unusual.

use serde_json::Value;

pub struct Forest {
    trees: Vec<ITree>,
    pub num_features: usize,
    denominator: f64,
}

struct ITree {
    left: Vec<i64>,
    right: Vec<i64>,
    feature: Vec<usize>,
    threshold: Vec<f64>,
    /// Node depth (root = 1) and average path length of its samples.
    depth: Vec<f64>,
    average: Vec<f64>,
}

impl Forest {
    #[allow(clippy::cast_precision_loss)]
    pub fn parse(document: &Value) -> Result<Self, String> {
        if document["format"] != "isolation-forest" {
            return Err("not an isolation-forest document".into());
        }
        let num_features = count(&document["num_features"], "num_features")?;
        let max_samples = count(&document["max_samples"], "max_samples")?;
        let trees = document["trees"]
            .as_array()
            .ok_or("trees missing")?
            .iter()
            .map(|t| ITree::parse(t, num_features))
            .collect::<Result<Vec<_>, _>>()?;
        let denominator = trees.len() as f64 * average_path_length(max_samples);
        Ok(Self {
            trees,
            num_features,
            denominator,
        })
    }

    /// The anomaly score of one row; missing values are refused, as sklearn does.
    #[allow(clippy::cast_possible_truncation)]
    pub fn score(&self, row: &[f64]) -> Result<f64, String> {
        if row.len() != self.num_features {
            return Err(format!(
                "expected {} features, got {}",
                self.num_features,
                row.len()
            ));
        }
        if row.iter().any(|x| x.is_nan()) {
            return Err("isolation forests take no missing values".into());
        }
        let x: Vec<f64> = row.iter().map(|&v| f64::from(v as f32)).collect();
        let mut total = 0.0;
        for tree in &self.trees {
            let leaf = tree.leaf(&x);
            total += tree.depth[leaf] + tree.average[leaf] - 1.0;
        }
        // A forest of one-sample trees has no depth: numpy's `where` keeps 1.
        let ratio = if self.denominator.abs() > 0.0 {
            total / self.denominator
        } else {
            1.0
        };
        // pow, not exp2: the result must equal numpy's 2 ** -ratio.
        Ok(std::hint::black_box(2.0_f64).powf(-ratio))
    }
}

impl ITree {
    fn parse(tree: &Value, num_features: usize) -> Result<Self, String> {
        let left: Vec<i64> = ints(&tree["left"], "left")?;
        let right: Vec<i64> = ints(&tree["right"], "right")?;
        let feature: Vec<i64> = ints(&tree["feature"], "feature")?;
        let samples: Vec<usize> = ints(&tree["samples"], "samples")?;
        let threshold: Vec<f64> = tree["threshold"]
            .as_array()
            .ok_or("threshold missing")?
            .iter()
            .map(|v| v.as_f64().ok_or("bad threshold"))
            .collect::<Result<_, _>>()?;
        let n = left.len();
        let lengths = [right.len(), feature.len(), samples.len(), threshold.len()];
        if n == 0 || lengths.iter().any(|&l| l != n) {
            return Err("tree arrays differ in length".into());
        }
        let (features, depth) = structure(&left, &right, &feature, num_features)?;
        Ok(Self {
            left,
            right,
            feature: features,
            threshold,
            depth,
            average: samples.into_iter().map(average_path_length).collect(),
        })
    }

    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    fn leaf(&self, x: &[f64]) -> usize {
        let mut node = 0;
        while self.left[node] != -1 {
            node = if x[self.feature[node]] <= self.threshold[node] {
                self.left[node] as usize
            } else {
                self.right[node] as usize
            };
        }
        node
    }
}

/// The split column of every inner node and every node's depth (root = 1),
/// checking that children come after their parent.
fn structure(
    left: &[i64],
    right: &[i64],
    feature: &[i64],
    num_features: usize,
) -> Result<(Vec<usize>, Vec<f64>), String> {
    let n = left.len();
    let (mut columns, mut depth) = (vec![0; n], vec![0.0; n]);
    depth[0] = 1.0;
    for node in 0..n {
        if left[node] == -1 {
            continue;
        }
        let column = usize::try_from(feature[node]).map_err(|_| "bad feature")?;
        if column >= num_features {
            return Err(format!("feature {column} out of range"));
        }
        columns[node] = column;
        for child in [left[node], right[node]] {
            let child = usize::try_from(child)
                .ok()
                .filter(|&c| c > node && c < n)
                .ok_or("bad child")?;
            depth[child] = depth[node] + 1.0;
        }
    }
    Ok((columns, depth))
}

/// sklearn's `_average_path_length`: the mean depth of an unsuccessful search
/// in a binary search tree of `n` samples.
#[allow(clippy::cast_precision_loss)]
fn average_path_length(n: usize) -> f64 {
    match n {
        0 | 1 => 0.0,
        2 => 1.0,
        _ => {
            let n = n as f64;
            2.0 * ((n - 1.0).ln() + std::f64::consts::EULER_GAMMA) - 2.0 * (n - 1.0) / n
        }
    }
}
fn count(v: &Value, what: &str) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("{what} missing"))
}

fn ints<T: TryFrom<i64>>(v: &Value, what: &str) -> Result<Vec<T>, String> {
    v.as_array()
        .ok_or_else(|| format!("{what} must be a list"))?
        .iter()
        .map(|x| {
            x.as_i64()
                .and_then(|i| T::try_from(i).ok())
                .ok_or_else(|| format!("bad {what}"))
        })
        .collect()
}
