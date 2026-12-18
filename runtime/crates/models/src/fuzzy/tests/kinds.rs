//! Term kinds beyond sets: vertical steps (both continuities), crisp
//! comparisons, flags, categories, inverse and combined terms, degrees
//! given directly; quantized inputs; only used terms are computed.

use serde_json::{Value, json};

use super::degrees::run;
use crate::fuzzy::Plan;

/// One input `x` with `terms`; rule `IF x IS <test> THEN r IS t`; the
/// degree of `t` as the value (scale 1, no rounding).
fn degree_of(input: &Value, test: &str, x: f64) -> f64 {
    let model = json!({
        "inputs": [input],
        "outputs": [{"name": "r", "defuzzify": "degrees", "terms": [{"name": "t"}]}],
        "ruleBases": [{"name": "b", "rules": [format!("IF x IS {test} THEN r IS t")]}]
    });
    run(&model, &[x])[0]
}

fn input(terms: &Value) -> Value {
    json!({"name": "x", "terms": terms})
}

#[test]
fn a_vertical_step_is_right_continuous_unless_left() {
    let step = json!([[0.0, 0.0], [5.0, 0.0], [5.0, 1.0], [10.0, 1.0]]);
    let right = input(&json!([{"name": "s", "points": step}]));
    let left = input(&json!([{"name": "s", "points": step, "continuity": "left"}]));
    assert_eq!(degree_of(&right, "s", 5.0), 1.0); // the later point wins
    assert_eq!(degree_of(&left, "s", 5.0), 0.0); // the earlier point wins
    assert_eq!(degree_of(&right, "s", 4.999), 0.0);
    assert_eq!(degree_of(&left, "s", 5.001), 1.0);
    assert_eq!(degree_of(&right, "s", 99.0), 1.0); // end value held
    assert_eq!(degree_of(&right, "s", -9.0), 0.0);
    let enhanced = input(&json!([{"name": "e", "points": [[0.0, 0.2], [4.0, 0.6], [4.0, 0.9]]}]));
    assert_eq!(degree_of(&enhanced, "e", 2.0), 0.4); // 0.2 + 0.4 · 2/4
    assert_eq!(degree_of(&enhanced, "e", 4.0), 0.9);
}

#[test]
fn comparisons_flags_and_direct_degrees() {
    let terms = json!([{"name": "ge5", "ge": 5.0}, {"name": "gt5", "gt": 5.0},
        {"name": "le5", "le": 5.0}, {"name": "lt5", "lt": 5.0}, {"name": "eq5", "eq": 5.0},
        {"name": "on", "singleton": 1.0}, {"name": "d", "direct": true}]);
    let x = input(&terms);
    for (test, at, want) in [
        ("ge5", 5.0, 1.0),
        ("gt5", 5.0, 0.0),
        ("le5", 5.0, 1.0),
        ("lt5", 5.0, 0.0),
        ("eq5", 5.0, 1.0),
        ("eq5", 5.5, 0.0),
        ("on", 1.0, 1.0),
        ("on", 0.0, 0.0),
        ("d", 0.25, 0.25),
        ("d", 1.7, 1.0), // clamped
        ("d", -0.2, 0.0),
    ] {
        assert_eq!(degree_of(&x, test, at), want, "{test} at {at}");
    }
}

#[test]
fn categories_inverse_and_combined_terms() {
    let x = json!({"name": "x", "categories": ["red", "green", "blue"], "terms": [
        {"name": "warm", "oneOf": ["red"]}, {"name": "cool", "oneOf": ["green", 2]},
        {"name": "notWarm", "not": "warm"}, {"name": "any", "anyOf": ["warm", "cool"]},
        {"name": "both", "allOf": ["warm", "cool"]}]});
    assert_eq!(degree_of(&x, "warm", 0.0), 1.0); // index 0 = red
    assert_eq!(degree_of(&x, "cool", 2.0), 1.0); // blue by index
    assert_eq!(degree_of(&x, "cool", 0.0), 0.0);
    assert_eq!(degree_of(&x, "notWarm", 1.0), 1.0); // 1 - 0
    assert_eq!(degree_of(&x, "any", 1.0), 1.0); // max(0, 1)
    assert_eq!(degree_of(&x, "both", 1.0), 0.0); // min(0, 1)
    assert_eq!(degree_of(&x, "warm", f64::NAN), 0.0); // unknown name: missing
    let mut wrong = x.clone();
    wrong["terms"][0]["oneOf"] = json!(["purple"]);
    let error = Plan::parse(&json!({"inputs": [wrong], "outputs": [], "ruleBases": []}));
    assert!(error.err().unwrap().contains("'purple' is not a category"));
    let mut later = x;
    later["terms"][2]["not"] = json!("any");
    let error = Plan::parse(&json!({"inputs": [later], "outputs": [], "ruleBases": []}));
    assert!(error.err().unwrap().contains("not an earlier term"));
}

#[test]
fn quantized_inputs_are_mapped_onto_codes_first() {
    let plain = json!({"name": "x", "range": [0.0, 1.0], "terms": [{"name": "high", "ge": 500.0}]});
    assert_eq!(degree_of(&plain, "high", 0.5), 0.0); // 0.5 < 500: off
    let mut on = plain.clone();
    on["quantize"] = json!({"codes": [0, 999]});
    // 0 + 0.5 · 999 = 499.5 → round 500 (half away from zero)
    assert_eq!(degree_of(&on, "high", 0.5), 1.0);
    on["quantize"]["rounding"] = json!("floor");
    assert_eq!(degree_of(&on, "high", 0.5), 0.0); // floor 499
    on["quantize"]["rounding"] = json!("round");
    assert_eq!(degree_of(&on, "high", 7.0), 1.0); // clamped to 1 → 999
    let mut no_range = on;
    no_range.as_object_mut().unwrap().remove("range");
    let error = Plan::parse(&json!({"inputs": [no_range], "outputs": [], "ruleBases": []}));
    assert!(error.err().unwrap().contains("`quantize` needs `range`"));
}

#[test]
fn only_terms_rules_read_are_computed() {
    let x = input(&json!([{"name": "a", "ge": 1.0}, {"name": "b", "ge": 2.0},
        {"name": "c", "not": "a"}, {"name": "d", "le": 9.0}]));
    let model = json!({
        "inputs": [x, {"name": "idle", "terms": [{"name": "t", "ge": 0.0}]}],
        "outputs": [{"name": "r", "defuzzify": "degrees", "terms": [{"name": "t"}]}],
        "ruleBases": [{"name": "b", "rules": ["IF x IS c THEN r IS t"]}]
    });
    let plan = Plan::parse(&model).unwrap();
    assert_eq!(plan.inputs[0].used, [0, 2]); // c, and a which c reads
    assert_eq!(plan.inputs[1].used, Vec::<usize>::new());
    assert_eq!(run(&model, &[0.0, 5.0])[0], 1.0); // 1 - (0 ≥ 1)
}
