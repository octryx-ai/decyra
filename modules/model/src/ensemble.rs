//! A set of boosters that answer together: one model, or several (e.g.
//! seeds) whose predictions are averaged as numpy does, or a package (one
//! released model version with its data, `package.rs`). Files may be pinned
//! by SHA-256, so a server runs exactly the released artifact. A booster
//! file is parsed once per process while in use: nodes, variants and
//! revisions that name the same content share one copy.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use decyra_sdk::CompileCx;
use serde::Deserialize;
use serde_json::Value;

use crate::explain::Method;
use crate::package::{self, Package};
use crate::xgboost::Booster;

/// `model` (with `rounds`), `models` or `package`; `sha256` pins the file.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetConfig {
    pub model: Option<String>,
    pub rounds: Option<usize>,
    pub sha256: Option<String>,
    pub models: Option<Vec<Member>>,
    /// A package file: boosters, data and version as one artifact.
    pub package: Option<String>,
    /// The input names in model order, for boosters saved without them
    /// (object inputs and explanation groups need names).
    pub features: Option<Vec<String>>,
}

impl SetConfig {
    /// The package in bundle file `path`, without a pin of its own (its
    /// members are pinned by their SHA-256 inside it).
    pub fn package(path: String) -> Self {
        Self {
            model: None,
            rounds: None,
            sha256: None,
            models: None,
            package: Some(path),
            features: None,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Member {
    pub model: String,
    pub rounds: Option<usize>,
    pub sha256: Option<String>,
}

pub(crate) struct Ensemble {
    pub members: Vec<(Arc<Booster>, Option<usize>)>,
    pub package: Option<Package>,
    /// Input names in model order: given, from the package, or the booster's.
    pub names: Arc<[String]>,
}

/// Boosters in use by the SHA-256 of their file.
static BOOSTERS: Mutex<BTreeMap<String, Weak<Booster>>> = Mutex::new(BTreeMap::new());

impl Ensemble {
    pub fn load(cx: &CompileCx<'_>, mut set: SetConfig) -> Result<Self, String> {
        let given = set.features.take();
        let (members, package) = members(cx, set)?;
        let mut loaded = Vec::with_capacity(members.len());
        for member in members {
            let booster = load(cx, &member.model, member.sha256.as_deref())?;
            loaded.push((booster, member.rounds));
        }
        if loaded
            .iter()
            .any(|(b, _)| b.num_features != loaded[0].0.num_features)
        {
            return Err("the models of an ensemble must take the same number of features".into());
        }
        let names = (given.or_else(|| package.as_ref().and_then(|p| p.features.clone())))
            .unwrap_or_else(|| loaded[0].0.feature_names.clone());
        let width = loaded[0].0.num_features;
        if !names.is_empty() && names.len() != width {
            return Err(format!(
                "{} feature names for a model of {width} features",
                names.len()
            ));
        }
        Ok(Self {
            members: loaded,
            package,
            names: names.into(),
        })
    }

    /// Per member: margin and prediction.
    pub fn predict(&self, row: &[f64]) -> Result<(Vec<f32>, Vec<f32>), String> {
        let mut margins = Vec::with_capacity(self.members.len());
        for (booster, rounds) in &self.members {
            margins.push(booster.margin(row, *rounds)?);
        }
        let predictions = (self.members.iter().zip(&margins))
            .map(|((booster, _), &m)| booster.transform(m))
            .collect();
        Ok((margins, predictions))
    }

    /// Contributions, averaged over the members like their predictions.
    #[allow(clippy::cast_precision_loss)]
    pub fn contributions(&self, row: &[f64], method: Method) -> Result<Vec<f32>, String> {
        let mut total: Option<Vec<f32>> = None;
        for (booster, rounds) in &self.members {
            let phi = match method {
                Method::Shap => booster.contributions(row, *rounds)?,
                Method::Saabas => booster.approx_contributions(row, *rounds)?,
            };
            total = Some(match total {
                None => phi,
                Some(sum) => sum.iter().zip(&phi).map(|(a, b)| a + b).collect(),
            });
        }
        let n = self.members.len() as f32;
        Ok(total
            .unwrap_or_default()
            .into_iter()
            .map(|x| x / n)
            .collect())
    }
}

/// The members a set names, and its package when it is one.
fn members(cx: &CompileCx<'_>, set: SetConfig) -> Result<(Vec<Member>, Option<Package>), String> {
    match (set.model, set.models, set.package) {
        (Some(model), None, None) => {
            let member = Member {
                model,
                rounds: set.rounds,
                sha256: set.sha256,
            };
            Ok((vec![member], None))
        }
        (None, Some(models), None)
            if !models.is_empty() && set.rounds.is_none() && set.sha256.is_none() =>
        {
            Ok((models, None))
        }
        (None, None, Some(file)) if set.rounds.is_none() => {
            let (members, package) = package::load(cx, &file, set.sha256.as_deref())?;
            Ok((members, Some(package)))
        }
        _ => Err("give either model (with optional rounds, sha256), models, \
                  or package (with optional sha256)"
            .into()),
    }
}

/// The booster of a bundle file, shared with every other user of the same
/// content; parsed only when no one holds it.
fn load(cx: &CompileCx<'_>, file: &str, sha256: Option<&str>) -> Result<Arc<Booster>, String> {
    let (bytes, digest) =
        package::pinned_bytes(cx, file, sha256).map_err(|e| format!("model {e}"))?;
    let mut boosters = BOOSTERS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(booster) = boosters.get(&digest).and_then(Weak::upgrade) {
        return Ok(booster);
    }
    boosters.retain(|_, booster| booster.strong_count() > 0);
    let booster = Arc::new(parse(file, bytes).map_err(|e| format!("model '{file}': {e}"))?);
    boosters.insert(digest, Arc::downgrade(&booster));
    Ok(booster)
}

/// A booster in `XGBoost`'s JSON, or its UBJSON (`*.ubj`).
fn parse(file: &str, bytes: &[u8]) -> Result<Booster, String> {
    let ubj = std::path::Path::new(file)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ubj"));
    if ubj {
        Booster::from_ubjson(bytes)
    } else {
        Booster::from_json(bytes)
    }
}

/// numpy's `mean` of `f32` values: summed in order in `f32`, then divided.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn mean(values: &[f32]) -> f32 {
    values
        .iter()
        .copied()
        .reduce(|a, b| a + b)
        .unwrap_or(f32::NAN)
        / values.len() as f32
}

/// The feature row in model order; anything not a number is missing (NaN).
pub(crate) fn row(names: &[String], inputs: &Value) -> Result<Vec<f64>, String> {
    let value = |v: Option<&Value>| v.and_then(Value::as_f64).unwrap_or(f64::NAN);
    match inputs {
        Value::Array(items) => Ok(items.iter().map(|v| value(Some(v))).collect()),
        Value::Object(map) if !names.is_empty() => {
            Ok(names.iter().map(|name| value(map.get(name))).collect())
        }
        Value::Object(_) => Err("the model has no feature names; give the inputs as a list".into()),
        other => Err(format!("inputs must be a list or an object, got {other}")),
    }
}
