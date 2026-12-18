//! A weight per consequent (text and table form), outputs and rule bases
//! without rules, the `list` output, and quoted names.

use serde_json::json;

use super::degrees::{model, run};
use crate::fuzzy::{Layout, Plan};

#[test]
fn each_consequent_has_its_own_weight() {
    // Degree 1 at x = 10: t gets 0.4, u 0.8 (×100).
    let each = ["IF x IS hi THEN r IS t WITH 4 AND r IS u WITH 8"];
    assert_eq!(run(&model(&each, "round"), &[10.0]), [40.0, 80.0]);
    // A single trailing WITH weighs every consequent, as before.
    let shared = ["IF x IS hi THEN r IS t AND r IS u WITH 8"];
    assert_eq!(run(&model(&shared, "round"), &[10.0]), [80.0, 80.0]);
    let first_only = ["IF x IS hi THEN r IS t WITH 4 AND r IS u"];
    assert_eq!(run(&model(&first_only, "round"), &[5.0]), [20.0, 50.0]); // 0.5 × 0.4, 0.5
}

#[test]
fn a_table_sets_several_outputs_with_weights() {
    let mut m = model(&[], "round");
    m["outputs"][0]["terms"] = json!([{"name": "t"}, {"name": "u"}]);
    m["outputs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "s", "defuzzify": "degrees", "scale": 100, "terms": [{"name": "a"}]}));
    let base = |rows| {
        json!([{"name": "b", "weightScale": 10,
                              "tables": [{"columns": ["x"], "then": ["r", "s"], "rows": rows}]}])
    };
    m["ruleBases"] = base(json!([["hi", "t", "a", 4, 8], ["hi", "u", "*", 5]]));
    // r.t = 0.4, r.u = 0.5, s.a = 0.8 at degree 1.
    assert_eq!(run(&m, &[10.0]), [40.0, 50.0, 80.0]);
    m["ruleBases"] = base(json!([["hi", "t", "a", 4, 8, 1]]));
    assert!(Plan::parse(&m).err().unwrap().contains("expected 3 cells"));
}

/// List cells: a condition cell of several terms (all hold), an output
/// cell of several terms, each with the row's weight or its own.
#[test]
fn table_cells_may_list_several_terms() {
    let text = model(
        &["IF x IS hi AND x IS hi THEN r IS t WITH 4 AND r IS u WITH 8"],
        "round",
    );
    let mut table = model(&[], "round");
    let weight_scale = text["ruleBases"][0]["weightScale"].clone();
    let base = |rows| json!([{"name": "b", "weightScale": weight_scale, "tables": [{"columns": ["x"], "then": "r", "rows": rows}]}]);
    table["ruleBases"] = base(json!([[["hi", "hi"], [["t", 4], ["u", 8]]]]));
    assert_eq!(run(&table, &[10.0]), run(&text, &[10.0]));
    assert_eq!(run(&table, &[10.0]), [40.0, 80.0]);
    // Terms without their own weight take the row's.
    table["ruleBases"] = base(json!([[["hi"], ["t", "u"], 8]]));
    assert_eq!(run(&table, &[10.0]), [80.0, 80.0]);
    table["ruleBases"] = base(json!([["hi", [["t", 4], "u"], 8]]));
    assert_eq!(run(&table, &[5.0]), [20.0, 40.0]);
    table["ruleBases"] = base(json!([["hi", [["t", -1]]]]));
    assert!(
        Plan::parse(&table)
            .err()
            .unwrap()
            .contains("not a number ≥ 0")
    );
}

/// A rule as data equals its text: `if` input → term(s), `then` output →
/// term, `[term, weight]` or a list of them, `with` for the rest.
#[test]
fn a_rule_as_data_equals_its_text() {
    let text = model(
        &["IF x IS hi AND x IS hi THEN r IS t WITH 4 AND r IS u WITH 8"],
        "round",
    );
    let mut data = text.clone();
    data["ruleBases"][0]["rules"] =
        json!([{"if": {"x": ["hi", "hi"]}, "then": {"r": [["t", 4], ["u", 8]]}}]);
    assert_eq!(run(&data, &[10.0]), run(&text, &[10.0]));
    data["ruleBases"][0]["rules"] =
        json!([{"if": {"x": "hi"}, "then": {"r": ["t", "u"]}, "with": 8}]);
    assert_eq!(run(&data, &[5.0]), [40.0, 40.0]);
    data["ruleBases"][0]["rules"] = json!([{"if": {"x": "!hi"}, "then": {"r": ["t", 2]}}]);
    assert_eq!(run(&data, &[0.0]), [20.0, 0.0]);
    data["ruleBases"][0]["rules"] = json!([{"if": {"x": "hi"}, "then": {}}]);
    assert!(Plan::parse(&data).err().unwrap().contains("sets no output"));
}

#[test]
fn outputs_and_bases_without_rules_load() {
    // A base without rules sets nothing; `r` (degrees) is 0 and the crisp
    // `z` without a setter is its default.
    let mut m = model(&[], "round");
    m["outputs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "z", "range": [0, 1], "default": 0.25, "terms": [{"name": "t", "triangle": [0, 0.5, 1]}]}));
    assert_eq!(run(&m, &[10.0]), [0.0, 0.0, 0.25]);
    m["ruleBases"] = json!([]);
    assert_eq!(run(&m, &[10.0]), [0.0, 0.0, 0.25]);
}

#[test]
fn a_list_output_gives_the_terms_above_the_threshold() {
    let rules = ["IF x IS hi THEN r IS t WITH 3 AND r IS u WITH 9 AND r IS v WITH 6"];
    let mut m = model(&rules, "round");
    m["outputs"][0]["defuzzify"] = json!("list");
    m["outputs"][0]["threshold"] = json!(50);
    m["outputs"][0]["terms"] = json!([{"name": "t"}, {"name": "u"}, {"name": "v"}]);
    let value = |m: &serde_json::Value| {
        let plan = Plan::parse(m).unwrap();
        let mut out = vec![f64::NAN; plan.width()];
        plan.evaluate(&[10.0], &mut out);
        let layout = Layout::new(&plan, false);
        crate::fixtures::output(&layout.values(&out)[0])
    };
    // Degrees 30, 90, 60: u and v reach 50, by position.
    let by_index = json!([{"term": "u", "degree": 90.0, "index": 1}, {"term": "v", "degree": 60.0, "index": 2}]);
    assert_eq!(value(&m), by_index);
    m["outputs"][0]["order"] = json!("degree");
    m["outputs"][0]["threshold"] = json!(0);
    let by_degree = json!([
        {"term": "u", "degree": 90.0, "index": 1},
        {"term": "v", "degree": 60.0, "index": 2},
        {"term": "t", "degree": 30.0, "index": 0}
    ]);
    assert_eq!(value(&m), by_degree);
    let mut wrong = model(&rules, "round");
    wrong["outputs"][0]["threshold"] = json!(1);
    assert!(
        Plan::parse(&wrong)
            .err()
            .unwrap()
            .contains("need `defuzzify: list`")
    );
}

#[test]
fn quoted_names_reach_the_terms() {
    let mut m = model(&[r#"IF "x" IS "¬hi" THEN r IS "a.b""#], "round");
    m["inputs"][0]["terms"] = json!([{"name": "¬hi", "shoulderRight": [0.0, 10.0]}]);
    m["outputs"][0]["terms"] = json!([{"name": "a.b"}]);
    assert_eq!(run(&m, &[10.0]), [100.0]);
    m["outputs"][0]["terms"] = json!([{"name": "a\nb"}]);
    assert!(Plan::parse(&m).err().unwrap().contains("control character"));
}
