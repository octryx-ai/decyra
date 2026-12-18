//! `XGBoost` JSON boosters (gbtree, numeric splits), evaluated with `XGBoost`'s
//! own semantics so results are bit-identical: inputs, thresholds, leaves and
//! the running margin are `f32`; a split goes left when `value < threshold`;
//! NaN follows the learned default branch; ±inf are ordinary values; the
//! margin starts at the base score and adds every tree's leaf in order.

use serde_json::Value;

use serde::Deserialize;

use crate::document::{Document, Model, ModelParams, Text};
use crate::flat::Flat;
use crate::tree::{Tree, parse_tree};

const SIGMOID: [&str; 2] = ["binary:logistic", "reg:logistic"];
const IDENTITY: [&str; 3] = ["binary:logitraw", "reg:squarederror", "reg:absoluteerror"];

pub struct Booster {
    trees: Vec<Tree>,
    /// The trees laid out for evaluation.
    flat: Flat,
    /// End index (exclusive) of each boosting round's trees.
    round_end: Vec<usize>,
    base_margin: f32,
    sigmoid: bool,
    pub num_features: usize,
    pub feature_names: Vec<String>,
}

impl Booster {
    /// A booster from its JSON document as a value (e.g. while converting).
    pub fn parse(document: &Value) -> Result<Self, String> {
        Self::of(Document::deserialize(document).map_err(|e| e.to_string())?)
    }

    /// A booster from the bytes of its JSON file, read without a value tree.
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        Self::of(serde_json::from_slice(bytes).map_err(|e| e.to_string())?)
    }

    /// A booster from the bytes of its UBJSON file (`*.ubj`).
    pub fn from_ubjson(bytes: &[u8]) -> Result<Self, String> {
        Self::of(crate::ubjson::from_slice(bytes)?)
    }

    #[allow(clippy::cast_possible_truncation)]
    fn of(document: Document) -> Result<Self, String> {
        let learner = document.learner;
        let objective = learner.objective.name.unwrap_or_default().0;
        let objective = objective.as_str();
        if !SIGMOID.contains(&objective) && !IDENTITY.contains(&objective) {
            return Err(format!("objective '{objective}' is not supported"));
        }
        let booster = learner.gradient_booster;
        if booster.name.as_ref().map(|n| n.0.as_str()) != Some("gbtree") {
            return Err("only gbtree boosters are supported".into());
        }
        let (num_features, base) = model_params(&learner.model_param)?;
        let sigmoid = SIGMOID.contains(&objective);
        let base_margin = if sigmoid {
            logit(base as f32)?
        } else {
            base as f32
        };
        let mut model = booster.model.unwrap_or_default();
        let trees = model.trees.take().ok_or("trees missing")?;
        let trees = (trees.into_iter())
            .map(|t| parse_tree(t, num_features))
            .collect::<Result<Vec<_>, _>>()?;
        let round_end = rounds(model, trees.len())?;
        let feature_names = (learner.feature_names.unwrap_or_default().into_iter())
            .map(|n| n.0)
            .collect();
        Ok(Self {
            flat: Flat::of(&trees)?,
            trees,
            round_end,
            base_margin,
            sigmoid,
            num_features,
            feature_names,
        })
    }

    /// The `f32` margin of the first `rounds` boosting rounds (all with `None`);
    /// allocates nothing.
    pub fn margin(&self, row: &[f64], rounds: Option<usize>) -> Result<f32, String> {
        if row.len() != self.num_features {
            return Err(format!(
                "expected {} features, got {}",
                self.num_features,
                row.len()
            ));
        }
        Ok(self.flat.sum(self.limit(rounds)?, row, self.base_margin))
    }

    #[allow(clippy::cast_possible_truncation)]
    fn row(&self, row: &[f64]) -> Result<Vec<f32>, String> {
        if row.len() != self.num_features {
            return Err(format!(
                "expected {} features, got {}",
                self.num_features,
                row.len()
            ));
        }
        Ok(row.iter().map(|&v| v as f32).collect())
    }

    /// Trees of the first `rounds` boosting rounds (all with `None`).
    fn limit(&self, rounds: Option<usize>) -> Result<usize, String> {
        match rounds {
            Some(0) => Err("rounds must be at least 1".into()),
            Some(n) if n < self.round_end.len() => Ok(self.round_end[n - 1]),
            _ => Ok(self.trees.len()),
        }
    }

    /// `TreeSHAP` contributions per feature plus the bias (last), in margin space.
    pub fn contributions(&self, row: &[f64], rounds: Option<usize>) -> Result<Vec<f32>, String> {
        let values: Vec<f32> = self.row(row)?;
        let mut phi = vec![0.0_f32; self.num_features + 1];
        for tree in &self.trees[..self.limit(rounds)?] {
            if !tree.has_covers() {
                return Err("the model has no node covers (sum_hessian)".into());
            }
            crate::shap::tree_shap(tree, &values, &mut phi);
        }
        phi[self.num_features] += self.base_margin;
        Ok(phi)
    }

    /// Saabas contributions per feature plus the bias (last), in margin space.
    pub fn approx_contributions(
        &self,
        row: &[f64],
        rounds: Option<usize>,
    ) -> Result<Vec<f32>, String> {
        let values: Vec<f32> = self.row(row)?;
        let mut phi = vec![0.0_f32; self.num_features + 1];
        let mut path = Vec::new();
        for tree in &self.trees[..self.limit(rounds)?] {
            if !tree.has_covers() {
                return Err("the model has no node covers (sum_hessian)".into());
            }
            crate::saabas::tree_saabas(tree, &values, &mut phi, &mut path);
        }
        phi[self.num_features] += self.base_margin;
        Ok(phi)
    }

    /// The objective's transform: `XGBoost`'s `f32` sigmoid, or identity.
    pub fn transform(&self, margin: f32) -> f32 {
        if self.sigmoid {
            sigmoid(margin)
        } else {
            margin
        }
    }
}

/// Feature count and base score; refuses multi-class and multi-target models.
fn model_params(params: &ModelParams) -> Result<(usize, f64), String> {
    let count = |v: &Option<Text>, default: usize| {
        v.as_ref()
            .and_then(|t| t.0.parse::<usize>().ok())
            .unwrap_or(default)
    };
    if count(&params.num_class, 0) > 1 || count(&params.num_target, 1) > 1 {
        return Err("multi-class and multi-target models are not supported".into());
    }
    // Newer versions write the base score as a list, e.g. "[5E-1]".
    let base = params.base_score.clone().unwrap_or_default().0;
    let first = base
        .trim()
        .trim_matches(['[', ']'])
        .split(',')
        .next()
        .unwrap_or("")
        .trim();
    let value = first.parse().map_err(|_| format!("base_score '{base}'"))?;
    Ok((count(&params.num_feature, 0), value))
}

fn rounds(model: Model, trees: usize) -> Result<Vec<usize>, String> {
    let indptr: Vec<usize> = if let Some(v) = model.iteration_indptr {
        (v.into_iter())
            .map(|i| i.0.and_then(|i| usize::try_from(i).ok()))
            .collect::<Option<_>>()
            .ok_or("bad iteration_indptr")?
    } else {
        let per_round = model.gbtree_model_param.num_parallel_tree;
        let per_round = per_round.and_then(|t| t.0.parse::<usize>().ok());
        let per_round = per_round.unwrap_or(1).max(1);
        (0..=trees).step_by(per_round).collect()
    };
    let ends: Vec<usize> = indptr.into_iter().skip(1).collect();
    if trees > 0 && ends.last() != Some(&trees) {
        return Err("iteration_indptr does not cover all trees".into());
    }
    Ok(ends)
}

/// `1 / (expf(min(-x, 88.7)) + 1 + 1e-16)` in `f32`, as `XGBoost` computes it.
fn sigmoid(margin: f32) -> f32 {
    let x = (-margin).min(88.7_f32);
    1.0 / ((x.exp() + 1.0) + 1e-16_f32)
}

/// The base score of logistic objectives in margin space: `-logf(1/p - 1)`.
fn logit(p: f32) -> Result<f32, String> {
    if !(p > 0.0 && p < 1.0) {
        return Err(format!("base_score {p} must lie strictly between 0 and 1"));
    }
    Ok(-((1.0 / p) - 1.0).ln())
}
