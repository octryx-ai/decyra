//! What the model nodes put out, typed for the variable catalog
//! (`NodeType::outputs`), so a rule can use a prediction by name.

use decyra_sdk::{Config, Variable};
use serde_json::Value;

/// `xgboost` (see `Xgboost::run`): with `inputs` `prediction` (a probability
/// for logistic objectives) and `predictions` (per member); `margin` with a
/// direct `model`; `variant` when a template picks one; `version` and
/// `data` of a package; `bias` and `contributions` with `explain`;
/// `shadow.*` when a shadow runs alongside.
pub(crate) fn xgboost(config: &Config) -> Vec<Variable> {
    let has = |key: &str| config.get(key).is_some_and(|v| !v.is_null());
    let mut out = Vec::new();
    if has("inputs") {
        out.push(Variable::new("prediction", "number"));
        out.push(Variable::new("predictions", "list"));
    }
    if has("model") && has("inputs") {
        out.push(Variable::new("margin", "number"));
    }
    if has("variant") {
        out.push(Variable::new("variant", "text"));
    }
    if has("package") || has("packages") || variants_have_packages(config) {
        out.push(Variable::new("version", "text"));
        out.push(Variable::new("data", "any"));
    }
    if has("explain") {
        out.push(Variable::new("bias", "number"));
        out.push(Variable::new("contributions", "list"));
    }
    if has("shadow") {
        out.push(Variable::new("shadow.variant", "text"));
        out.push(Variable::new("shadow.prediction", "number"));
    }
    out
}

fn variants_have_packages(config: &Config) -> bool {
    let variants = config.get("variants").and_then(Value::as_object);
    (variants.into_iter().flatten()).any(|(_, set)| set.get("package").is_some())
}

/// `isolation_forest`: the anomaly `score` of the row.
pub(crate) fn isolation_forest() -> Vec<Variable> {
    vec![Variable::new("score", "number")]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn config(value: serde_json::Value) -> decyra_sdk::Config {
        serde_json::from_value(value).unwrap()
    }

    fn paths(config: &decyra_sdk::Config) -> Vec<(String, String)> {
        (super::xgboost(config).into_iter())
            .map(|v| (v.path, v.kind))
            .collect()
    }

    #[test]
    fn a_package_puts_out_a_numeric_prediction_and_its_version() {
        let listed = paths(&config(
            json!({"package": "m/package.json", "inputs": "${x}"}),
        ));
        let has = |path: &str, kind: &str| listed.contains(&(path.into(), kind.into()));
        assert!(has("prediction", "number") && has("predictions", "list"));
        assert!(has("version", "text") && !has("margin", "number"));
    }

    #[test]
    fn without_inputs_only_the_pick_is_put_out() {
        let listed = paths(&config(
            json!({"packages": "m/*/package.json", "variantBy": "version", "variant": "${v}"}),
        ));
        let names: Vec<&str> = listed.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names, ["variant", "version", "data"]);
    }

    #[test]
    fn the_options_add_what_they_put_out() {
        let listed = paths(&config(json!({
            "model": "m.json", "explain": 2, "inputs": "${x}",
            "variants": {"a": {"package": "a/package.json"}}, "variant": "${v}", "shadow": "a",
        })));
        for path in [
            "margin",
            "bias",
            "contributions",
            "variant",
            "version",
            "shadow.prediction",
        ] {
            assert!(listed.iter().any(|(p, _)| p == path), "{path}: {listed:?}");
        }
    }
}
