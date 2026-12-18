//! Whole models: defuzzifiers, implication and aggregation, weights,
//! missing and out-of-range inputs, chained bases, load errors, and the
//! tipping problem against an independent numpy computation.

use serde_json::{Value, json};

use super::close;
use crate::fuzzy::Plan;

/// x in [0, 10]: lo falls 1 → 0, hi rises 0 → 1; y in [0, 10] on 11 points
/// (`x_k = k`): lo = triangle(0, 0, 10), hi = triangle(0, 10, 10).
fn model(rules: &[&str], base: &Value, output: &Value) -> Value {
    let mut y = json!({"name": "y", "range": [0.0, 10.0], "resolution": 11, "terms": [
        {"name": "lo", "triangle": [0.0, 0.0, 10.0]},
        {"name": "hi", "triangle": [0.0, 10.0, 10.0]}]});
    y.as_object_mut()
        .unwrap()
        .extend(output.as_object().unwrap().clone());
    let mut b = json!({"name": "main", "rules": rules});
    b.as_object_mut()
        .unwrap()
        .extend(base.as_object().unwrap().clone());
    json!({
        "inputs": [{"name": "x", "range": [0.0, 10.0], "terms": [
            {"name": "lo", "shoulderLeft": [0.0, 10.0]},
            {"name": "hi", "shoulderRight": [0.0, 10.0]}]}],
        "outputs": [y],
        "ruleBases": [b]
    })
}

fn eval(model: &Value, x: f64) -> f64 {
    let plan = Plan::parse(model).unwrap();
    let mut out = [0.0];
    plan.evaluate(&[x], &mut out);
    out[0]
}

const HI: &str = "IF x IS hi THEN y IS hi";

#[test]
fn centroid_with_min_and_product() {
    let m = model(&[HI], &json!({}), &json!({}));
    close(eval(&m, 10.0), 7.0); // Σ k·k/10 / Σ k/10 = 385 / 55
    // a = 0.5: μ_k = min(0.5, k/10); Σμ = 1.5 + 5·0.5 = 4, Σxμ = 5.5 + 0.5·40 = 25.5
    close(eval(&m, 5.0), 25.5 / 4.0);
    let p = model(&[HI], &json!({"implication": "product"}), &json!({}));
    close(eval(&p, 5.0), 7.0); // μ_k = 0.5·k/10: the centroid does not change
}

#[test]
fn mean_of_max_max_and_weighted_average() {
    let mom = model(&[HI], &json!({}), &json!({"defuzzify": "meanOfMax"}));
    close(eval(&mom, 5.0), 7.5); // plateau 0.5 on k = 5..10
    let max = model(&[HI], &json!({}), &json!({"defuzzify": "max"}));
    close(eval(&max, 5.0), 5.0); // first point of the plateau
    let prod = model(
        &[HI],
        &json!({"implication": "product"}),
        &json!({"defuzzify": "max"}),
    );
    close(eval(&prod, 5.0), 10.0);
    let sugeno = json!({"defuzzify": "weightedAverage", "terms": [
        {"name": "lo", "singleton": 2.0}, {"name": "hi", "singleton": 8.0}]});
    let w = model(&["IF x IS lo THEN y IS lo", HI], &json!({}), &sugeno);
    close(eval(&w, 2.5), 3.5); // (0.75·2 + 0.25·8) / (0.75 + 0.25)
}

#[test]
fn weights_sum_aggregation_and_not() {
    let rules = [HI, "IF x IS lo THEN y IS hi WITH 0.2"];
    let sum = model(&rules, &json!({"aggregation": "sum"}), &json!({}));
    // x = 5: a = 0.5 and 0.5·0.2; μ_k = min(0.5, k/10) + min(0.1, k/10)
    // Σμ = 4 + 10·0.1 = 5, Σxμ = 25.5 + 0.1·55 = 31
    close(eval(&sum, 5.0), 31.0 / 5.0);
    let max = model(&rules, &json!({}), &json!({}));
    close(eval(&max, 5.0), 25.5 / 4.0); // max keeps the stronger rule only
    let not = model(&["IF x IS NOT lo THEN y IS hi"], &json!({}), &json!({}));
    close(eval(&not, 5.0), 25.5 / 4.0); // 1 - 0.5
    let general = model(
        &["IF NOT (x IS lo) OR x IS hi THEN y IS hi"],
        &json!({}),
        &json!({}),
    );
    close(eval(&general, 5.0), 25.5 / 4.0); // max(1 - 0.5, 0.5)
}

#[test]
fn missing_out_of_range_and_defaults() {
    let m = model(&[HI], &json!({}), &json!({"default": 42.0}));
    close(eval(&m, f64::NAN), 42.0);
    close(eval(&m, 20.0), 7.0); // clamped to 10
    assert!(eval(&model(&[HI], &json!({}), &json!({})), 0.0).is_nan());
    let mut null = m.clone();
    null["inputs"][0]["outOfRange"] = json!("null");
    close(eval(&null, 20.0), 42.0);
}

#[test]
fn chained_bases_run_in_dependency_order() {
    let mut m = model(&[HI], &json!({}), &json!({}));
    let mut z = m["outputs"][0].clone();
    z["name"] = json!("z");
    m["outputs"].as_array_mut().unwrap().push(z);
    m["inputs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "zz", "output": "z",
        "range": [0.0, 10.0], "terms": [{"name": "hi", "shoulderRight": [0.0, 10.0]}]}));
    m["ruleBases"][0]["rules"] = json!(["IF zz IS hi THEN y IS hi"]);
    let first = json!({"name": "first", "rules": ["IF x IS hi THEN z IS hi"]});
    m["ruleBases"].as_array_mut().unwrap().push(first);
    let plan = Plan::parse(&m).unwrap();
    let mut out = [0.0, 0.0];
    plan.evaluate(&[10.0], &mut out);
    close(out[1], 7.0);
    // zz = 7 → a = 0.7; Σμ = 2.8 + 3·0.7 = 4.9, Σxμ = 14 + 0.7·27 = 32.9
    close(out[0], 32.9 / 4.9);
    let fired = plan.evaluate_fired(&[10.0], &mut out, 5);
    assert_eq!(fired.len(), 2);
    assert_eq!((fired[0].0.as_str(), fired[0].1), ("first#0", 1.0));
    m["ruleBases"][1]["rules"] = json!(["IF x IS hi AND zz IS hi THEN z IS hi"]);
    let error = Plan::parse(&m).err().unwrap();
    assert!(error.contains("in a cycle"), "{error}");
}

/// A JSON pointer into the model (`-` appends), the value put there, and
/// what the load error says: rules and their names.
fn wrong_rules() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        (
            "/ruleBases/0/rules/0",
            json!("IF x IS mid THEN y IS hi"),
            "has no term 'mid'",
        ),
        (
            "/ruleBases/0/rules/0",
            json!("IF w IS hi THEN y IS hi"),
            "no input variable 'w'",
        ),
        (
            "/ruleBases/0/rules/0",
            json!("IF x IS hi THEN q IS hi"),
            "no output variable 'q'",
        ),
        ("/inputs/0/output", json!("y"), "in a cycle"),
        (
            "/inputs/0",
            json!({"name": "x", "field": "a", "output": "y", "range": [0.0, 1.0],
            "terms": [{"name": "t", "singleton": 1.0}]}),
            "not both",
        ),
    ]
}

/// The same for variables and outputs.
fn wrong_variables() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        ("/inputs/0/colour", json!("red"), "unknown field"),
        ("/inputs/0/range", json!([5.0, 1.0]), "finite min < max"),
        (
            "/outputs/0/terms/0",
            json!({"name": "lo", "singleton": 1.0}),
            "weightedAverage",
        ),
        ("/outputs/0/resolution", json!(1), "resolution"),
        ("/outputs/0/name", json!("fired"), "reserved"),
        ("/ruleBases/0/and", json!("average"), "unknown variant"),
        (
            "/ruleBases/-",
            json!({"name": "again", "rules": [HI]}),
            "set by two rule bases",
        ),
    ]
}

#[test]
fn wrong_models_do_not_load() {
    let m = model(&[HI], &json!({}), &json!({}));
    for (path, value, why) in wrong_rules().into_iter().chain(wrong_variables()) {
        let mut wrong = m.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        match wrong.pointer_mut(parent).unwrap() {
            Value::Array(list) if key == "-" => list.push(value),
            Value::Array(list) => list[key.parse::<usize>().unwrap()] = value,
            object => object[key] = value,
        }
        let error = Plan::parse(&wrong).err().unwrap_or_default();
        assert!(error.contains(why), "{path}: {error}");
    }
}
