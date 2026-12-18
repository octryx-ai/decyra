//! Node `xgboost`: one model, ensemble or package; or several named variants
//! of which a template picks one per event (e.g. a tenant's pinned model),
//! plus an optional shadow variant that is evaluated alongside and reported
//! without affecting the prediction. A shadow that should not delay the
//! answer is a second `xgboost` node that `respond` does not depend on: it
//! runs after the response with its own time, and shares the boosters.
//! Without `inputs` the node scores nothing: it only finds the variant and
//! reports its name, `version` and `data` (a probe for a package's data).

use std::collections::BTreeMap;

use decyra_sdk::variants::Pick;
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ensemble::{Ensemble, Member, SetConfig, mean, row};
use crate::explain::{self, Explain, Options};

pub(crate) struct XgboostType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct XgboostConfig {
    /// Bundle file with the booster in `XGBoost`'s JSON, or UBJSON as `*.ubj`.
    model: Option<String>,
    /// Use only the first n boosting rounds (with `model`).
    rounds: Option<usize>,
    /// The SHA-256 the `model` file must have.
    sha256: Option<String>,
    /// An ensemble instead of `model`: the predictions are averaged in `f32`,
    /// summed in order, as numpy's `mean` over the members' predictions.
    models: Option<Vec<Member>>,
    /// A package file instead of `model`: boosters, `data` (e.g. cuts) and
    /// `version` of one released model as one artifact; `sha256` pins it.
    package: Option<String>,
    /// Named model sets; `variant` picks one per event.
    #[serde(default)]
    variants: BTreeMap<String, SetConfig>,
    /// Variants found in the bundle: a glob over bundle paths, e.g.
    /// `models/*/package.json`; each package is a variant named after its
    /// folder below the fixed part of the pattern (`models/base/…` → `base`).
    packages: Option<String>,
    /// Pick variants by a package field instead of their name: `version` or
    /// a path below `data`, e.g. `data.bundle_sha256` (unique per variant).
    #[serde(rename = "variantBy")]
    variant_by: Option<String>,
    /// Which variant (a template, e.g. a tenant property): its name, or with
    /// `variantBy` the field's value; `null` means the model given directly.
    variant: Option<Value>,
    /// A variant evaluated alongside; reported as `shadow`, never decides.
    shadow: Option<String>,
    /// Input names in model order for boosters saved without them; for the
    /// direct model and every variant that names none itself. A list, or a
    /// table reference `<file>#/<pointer>` to one (`tables/model.json#/inputs`).
    #[serde(rename = "featureNames")]
    feature_names: Option<crate::names::Names>,
    /// The features: a list in model order, or an object by feature name.
    /// `null` or a missing name is a missing value (NaN). Without: no
    /// prediction, only `variant`, `version` and `data` of the pick.
    inputs: Option<Value>,
    /// Add the strongest contributions (log-odds) to the output: a number
    /// (that many largest `TreeSHAP` contributions) or `{method: shap|saabas,
    /// top, rank: largest|positive|absolute, groups: [{group, prefixes}],
    /// roundDigits}`; for an ensemble the members' contributions averaged.
    explain: Option<Explain>,
}

struct Xgboost {
    direct: Option<Ensemble>,
    variants: BTreeMap<String, Ensemble>,
    /// Which variant an event asks for (`variant`, `variantBy`).
    pick: Pick,
    shadow: Option<String>,
    inputs: Option<Template>,
    explain: Option<Options>,
}

impl NodeType for XgboostType {
    fn kind(&self) -> &'static str {
        "xgboost"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<XgboostConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        crate::outputs::xgboost(config)
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: XgboostConfig = parse_config(config)?;
        let feature_names = config.feature_names.map(|n| n.resolve(cx)).transpose()?;
        let given = config.model.is_some() || config.models.is_some() || config.package.is_some();
        let direct = given
            .then(|| {
                let set = SetConfig {
                    model: config.model,
                    rounds: config.rounds,
                    sha256: config.sha256,
                    models: config.models,
                    package: config.package,
                    features: feature_names.clone(),
                };
                Ensemble::load(cx, set)
            })
            .transpose()?;
        let sets = listed_and_found(cx, config.variants, config.packages.as_deref())?;
        let variants = variants(cx, sets, feature_names.as_ref())?;
        let keys = match config.variant_by {
            Some(field) => Some((field.clone(), crate::discover::keys(&field, &variants)?)),
            None => None,
        };
        if direct.is_none() && (variants.is_empty() || config.variant.is_none()) {
            return Err("give model, models or package, or variants with variant".into());
        }
        check_scoring(
            config.shadow.as_deref(),
            config.explain.is_some(),
            config.inputs.is_some(),
            &variants,
        )?;
        let variant = config.variant.map(|v| cx.template(&v)).transpose()?;
        Ok(Box::new(Xgboost {
            direct,
            variants,
            pick: Pick::new(variant, keys),
            shadow: config.shadow,
            inputs: config.inputs.map(|v| cx.template(&v)).transpose()?,
            explain: config.explain.map(Explain::options),
        }))
    }
}

/// Output: `{prediction, predictions}` (prediction = probability for logistic
/// objectives; `predictions` per member), `margin` for a single model,
/// `variant` when one was picked, `version` and `data` of a package,
/// `shadow` when one runs alongside. Without `inputs` only `variant`,
/// `version` and `data`.
#[async_trait]
impl Node for Xgboost {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let (name, ensemble) = self.pick.choose(ev, &self.variants, self.direct.as_ref())?;
        let Some(inputs) = &self.inputs else {
            let mut out = json!({});
            if let Some(name) = name {
                out["variant"] = json!(name);
            }
            describe(ensemble, &mut out);
            return Ok(out);
        };
        let inputs = ev.template(inputs)?;
        let row = row(&ensemble.names, &inputs)?;
        let (margins, predictions) = ensemble.predict(&row)?;
        let mut out = json!({
            "prediction": f64::from(mean(&predictions)),
            "predictions": predictions.iter().map(|&p| f64::from(p)).collect::<Vec<_>>(),
        });
        if let [margin] = margins[..] {
            out["margin"] = json!(f64::from(margin));
        }
        if let Some(name) = name {
            out["variant"] = json!(name);
        }
        describe(ensemble, &mut out);
        if let Some(options) = &self.explain {
            let phi = ensemble.contributions(&row, options.method)?;
            out["bias"] = json!(f64::from(phi[phi.len() - 1]));
            out["contributions"] = explain::strongest(&ensemble.names, &row, &phi, options);
        }
        if let Some(shadow) = &self.shadow {
            out["shadow"] = self.shadow(shadow, &inputs);
        }
        Ok(out)
    }
}

impl Xgboost {
    /// The shadow's prediction; a failure is reported, never raised.
    fn shadow(&self, name: &str, inputs: &Value) -> Value {
        let ensemble = &self.variants[name];
        let result = row(&ensemble.names, inputs).and_then(|row| ensemble.predict(&row));
        let mut out = match result {
            Ok((_, predictions)) => {
                json!({"variant": name, "prediction": f64::from(mean(&predictions))})
            }
            Err(error) => json!({"variant": name, "error": error}),
        };
        if let Some(package) = &ensemble.package {
            out["version"] = json!(package.version);
        }
        out
    }
}

/// A shadow is a variant; a shadow and `explain` need `inputs` to score.
fn check_scoring(
    shadow: Option<&str>,
    explain: bool,
    scores: bool,
    variants: &BTreeMap<String, Ensemble>,
) -> Result<(), String> {
    if let Some(shadow) = shadow.filter(|s| !variants.contains_key(*s)) {
        return Err(format!("shadow '{shadow}' is not a variant"));
    }
    if !scores && (shadow.is_some() || explain) {
        return Err("shadow and explain need inputs".into());
    }
    Ok(())
}

/// The package's `version` and `data` (when it has any) for the output.
fn describe(ensemble: &Ensemble, out: &mut Value) {
    if let Some(package) = &ensemble.package {
        out["version"] = json!(package.version);
        if !package.data.is_null() {
            out["data"] = package.data.clone();
        }
    }
}

/// The listed variants plus the packages `pattern` finds; names are unique.
fn listed_and_found(
    cx: &CompileCx<'_>,
    mut sets: BTreeMap<String, SetConfig>,
    pattern: Option<&str>,
) -> Result<BTreeMap<String, SetConfig>, String> {
    let Some(pattern) = pattern else {
        return Ok(sets);
    };
    for (name, set) in crate::discover::packages(&cx.file_paths(), pattern)? {
        if sets.insert(name.clone(), set).is_some() {
            return Err(format!(
                "packages '{pattern}': variant '{name}' is also listed"
            ));
        }
    }
    Ok(sets)
}

/// The named model sets; a set without own names takes the node's.
fn variants(
    cx: &CompileCx<'_>,
    sets: BTreeMap<String, SetConfig>,
    names: Option<&Vec<String>>,
) -> Result<BTreeMap<String, Ensemble>, String> {
    let mut variants = BTreeMap::new();
    for (name, mut set) in sets {
        set.features = set.features.or_else(|| names.cloned());
        let loaded = Ensemble::load(cx, set).map_err(|e| format!("variant '{name}': {e}"))?;
        variants.insert(name, loaded);
    }
    Ok(variants)
}
