//! The `degrees` mode (term degrees scaled and rounded, no
//! defuzzification), scaled weights, combining bases, and chaining a
//! `degrees` output into a later base.

use serde_json::{Value, json};

use super::close;
use crate::fuzzy::Plan;

pub(super) fn run(model: &Value, values: &[f64]) -> Vec<f64> {
    let plan = Plan::parse(model).unwrap();
    let mut out = vec![f64::NAN; plan.width()];
    plan.evaluate(values, &mut out);
    out
}

/// x in [0, 10] with `hi` rising 0 → 1 (degree x/10); output `r` with
/// terms `t`, `u` as degrees ×100.
pub(super) fn model(rules: &[&str], rounding: &str) -> Value {
    json!({
        "inputs": [{"name": "x", "range": [0.0, 10.0], "terms": [
            {"name": "hi", "shoulderRight": [0.0, 10.0]}]}],
        "outputs": [{"name": "r", "defuzzify": "degrees", "scale": 100, "rounding": rounding,
                     "terms": [{"name": "t"}, {"name": "u"}]}],
        "ruleBases": [{"name": "b", "weightScale": 10, "rules": rules}]
    })
}

#[test]
fn degrees_are_scaled_and_rounded_exactly() {
    let full = run(&model(&["IF x IS hi THEN r IS t"], "round"), &[10.0]);
    assert_eq!(full, [100.0, 0.0]); // 1 × 100; `u` fired nothing: 0
    let rule = ["IF x IS hi THEN r IS t"];
    // x = 3.367: degree 0.3367, × 100 = 33.67
    assert_eq!(run(&model(&rule, "round"), &[3.367])[0], 34.0);
    assert_eq!(run(&model(&rule, "floor"), &[3.367])[0], 33.0);
    close(run(&model(&rule, "none"), &[3.367])[0], 33.67);
    assert_eq!(run(&model(&rule, "round"), &[f64::NAN]), [0.0, 0.0]);
}

#[test]
fn scaled_weights_with_product_or_min() {
    let rule = ["IF x IS hi THEN r IS t WITH 8"];
    assert_eq!(run(&model(&rule, "round"), &[10.0])[0], 80.0); // 1 × 8/10
    assert_eq!(run(&model(&rule, "round"), &[5.0])[0], 40.0); // 0.5 × 0.8
    let mut by_min = model(&rule, "round");
    by_min["ruleBases"][0]["weighting"] = json!("min");
    assert_eq!(run(&by_min, &[5.0])[0], 50.0); // min(0.5, 0.8)
    let mut over = model(&["IF x IS hi THEN r IS t WITH 12"], "round");
    let error = Plan::parse(&over).err().unwrap();
    assert!(error.contains("above `weightScale`"), "{error}");
    over["ruleBases"][0]["weightScale"] = json!(0);
    assert!(Plan::parse(&over).is_err());
}

/// Two bases set `r`: one with degree 0.6 (x = 6), one with 0.7 · weight.
fn two_bases(combine: &str, weight: u32) -> Value {
    let mut m = model(&["IF x IS hi THEN r IS t"], "round");
    m["outputs"][0]["combine"] = json!(combine);
    let second = format!("IF x IS hi THEN r IS t WITH {weight}");
    m["ruleBases"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "c", "weightScale": 10, "rules": [second]}));
    m
}

#[test]
fn bases_combine_by_max_or_clamped_sum() {
    assert_eq!(run(&two_bases("max", 5), &[6.0])[0], 60.0); // max(0.6, 0.3)
    assert_eq!(run(&two_bases("sumClamped", 5), &[6.0])[0], 90.0); // 0.6 + 0.3
    assert_eq!(run(&two_bases("sumClamped", 10), &[6.0])[0], 100.0); // min(1, 1.2)
    let mut centroid = two_bases("max", 5);
    centroid["outputs"][0] = json!({"name": "r", "range": [0.0, 1.0], "terms": [
        {"name": "t", "triangle": [0.0, 1.0, 1.0]}, {"name": "u", "triangle": [0.0, 0.0, 1.0]}]});
    let error = Plan::parse(&centroid).err().unwrap();
    assert!(error.contains("set by two rule bases"), "{error}");
}

#[test]
fn a_degrees_output_feeds_a_later_base() {
    let mut m = model(&["IF z IS t THEN r IS u"], "round");
    m["outputs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "mid", "defuzzify": "degrees",
        "terms": [{"name": "t"}]}));
    m["inputs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "z", "output": "mid"}));
    let first = json!({"name": "first", "rules": ["IF x IS hi THEN mid IS t"]});
    m["ruleBases"].as_array_mut().unwrap().push(first);
    // Declared after its reader; runs first. mid.t = 0.6, then r.u = 0.6.
    let out = run(&m, &[6.0]);
    assert_eq!(out[1], 60.0);
    close(out[2], 0.6); // mid unscaled (scale 1, no rounding)
    m["ruleBases"][1]["rules"] = json!(["IF z IS t THEN mid IS t"]);
    let error = Plan::parse(&m).err().unwrap();
    assert!(error.contains("in a cycle"), "{error}");
    m["inputs"][1]["terms"] = json!([{"name": "t", "direct": true}]);
    let error = Plan::parse(&m).err().unwrap();
    assert!(error.contains("no own terms"), "{error}");
}

#[test]
fn degrees_outputs_reject_what_they_do_not_use() {
    for (field, value, why) in [
        ("default", json!(1.0), "no default"),
        ("scale", json!(0.0), "positive"),
        (
            "terms",
            json!([{"name": "t", "singleton": 1.0}]),
            "names only",
        ),
    ] {
        let mut m = model(&["IF x IS hi THEN r IS t"], "round");
        m["outputs"][0][field] = value;
        let error = Plan::parse(&m).err().unwrap_or_default();
        assert!(error.contains(why), "{field}: {error}");
    }
    let mut crisp = model(&["IF x IS hi THEN r IS t"], "round");
    crisp["outputs"][0]["defuzzify"] = json!("centroid");
    let error = Plan::parse(&crisp).err().unwrap();
    assert!(error.contains("need `defuzzify: degrees`"), "{error}");
}
