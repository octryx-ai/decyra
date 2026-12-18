//! Data per term of a `list` output, unknown categories as a default
//! category, and half-to-even rounding.

use serde_json::{Value, json};

use super::degrees::{model, run};
use crate::fuzzy::{Layout, Plan, inputs};
use crate::read::Names;

/// The first output's value for the record `from`.
fn value(m: &Value, from: &Value) -> Value {
    let plan = Plan::parse(m).unwrap();
    let names = Names::new(&plan.fields().iter().cloned().map(Some).collect::<Vec<_>>());
    let record = crate::fixtures::input(from);
    let values = inputs(&plan, &names, &[record]).unwrap();
    let mut out = vec![f64::NAN; plan.width()];
    plan.evaluate(&values, &mut out);
    crate::fixtures::output(&Layout::new(&plan, false).values(&out)[0])
}

/// Output `r` as a list with terms t, u, v and `data`; t gets 0.3, u 0.9.
fn listed(data: Value) -> Value {
    let mut m = model(
        &["IF x IS hi THEN r IS t WITH 3 AND r IS u WITH 9"],
        "round",
    );
    m["outputs"][0]["defuzzify"] = json!("list");
    m["outputs"][0]["terms"] = json!([{"name": "t"}, {"name": "u"}, {"name": "v"}]);
    m["outputs"][0]["data"] = data;
    m
}

#[test]
fn list_items_carry_their_terms_data() {
    let by_position = listed(json!({"columns": ["kind", "hint"],
        "rows": [["a", "first"], {"hint": "second"}, null]}));
    assert_eq!(
        value(&by_position, &json!({"x": 10})),
        json!([
            {"term": "t", "degree": 30.0, "index": 0, "data": {"kind": "a", "hint": "first"}},
            {"term": "u", "degree": 90.0, "index": 1, "data": {"hint": "second"}}
        ])
    );
    let by_name = listed(json!({"columns": ["n"], "rows": {"u": [7]}}));
    assert_eq!(
        value(&by_name, &json!({"x": 10})),
        json!([
            {"term": "t", "degree": 30.0, "index": 0, "data": {}},
            {"term": "u", "degree": 90.0, "index": 1, "data": {"n": 7}}
        ])
    );
}

#[test]
fn list_data_errors() {
    let err = |data: Value| Plan::parse(&listed(data)).err().unwrap();
    let e = err(json!({"columns": ["n"], "rows": {"w": [1]}}));
    assert!(e.contains("data: 'w' is no term of the output"), "{e}");
    let e = err(json!({"columns": ["n"], "rows": [[1], [2], [3], [4]]}));
    assert!(e.contains("more rows than terms"), "{e}");
    let e = err(json!({"columns": ["n"], "rows": [[1, 2]]}));
    assert!(e.contains("data 't': one value per column"), "{e}");
    let e = err(json!({"columns": ["n", "n"], "rows": []}));
    assert!(e.contains("column 'n' is empty or not unique"), "{e}");
    let mut crisp = listed(json!({"columns": ["n"], "rows": []}));
    crisp["outputs"][0]["defuzzify"] = json!("degrees");
    let e = Plan::parse(&crisp).err().unwrap();
    assert!(e.contains("`degreesAs` need `defuzzify: list`"), "{e}");
}

/// Input `c` over red, green, blue with `unknown`; r.t = degree of `cool`
/// (green), r.u = degree of `warm` (red), ×100.
fn colours(unknown: &Value) -> Value {
    json!({
        "inputs": [{"name": "c", "categories": ["red", "green", "blue"], "unknown": unknown,
                    "terms": [{"name": "cool", "oneOf": ["green"]}, {"name": "warm", "oneOf": ["red"]}]}],
        "outputs": [{"name": "r", "defuzzify": "degrees", "scale": 100,
                     "terms": [{"name": "t"}, {"name": "u"}]}],
        "ruleBases": [{"name": "b", "rules": ["IF c IS cool THEN r IS t", "IF c IS NOT warm THEN r IS u"]}]
    })
}

#[test]
fn unknown_category_counts_as_the_default() {
    let missing = colours(&json!("missing"));
    // Unknown name: missing, so `cool` 0 and `NOT warm` 1.
    assert_eq!(
        value(&missing, &json!({"c": "pink"})),
        json!({"t": 0.0, "u": 100.0})
    );
    let green = colours(&json!({"default": "green"}));
    assert_eq!(
        value(&green, &json!({"c": "pink"})),
        json!({"t": 100.0, "u": 100.0})
    );
    assert_eq!(
        value(&green, &json!({"c": 7})),
        json!({"t": 100.0, "u": 100.0})
    ); // no position
    assert_eq!(
        value(&green, &json!({"c": "red"})),
        json!({"t": 0.0, "u": 0.0})
    );
    assert_eq!(value(&green, &json!({"c": 0})), json!({"t": 0.0, "u": 0.0})); // red by position
    // A missing field stays missing.
    assert_eq!(value(&green, &json!({})), json!({"t": 0.0, "u": 100.0}));
    let by_position = colours(&json!({"default": 1}));
    assert_eq!(
        value(&by_position, &json!({"c": ""})),
        json!({"t": 100.0, "u": 100.0})
    );
}

#[test]
fn unknown_default_errors() {
    let e = Plan::parse(&colours(&json!({"default": 3}))).err().unwrap();
    assert!(
        e.contains("unknown: 3 is no position of `categories`"),
        "{e}"
    );
    let e = Plan::parse(&colours(&json!({"default": "pink"})))
        .err()
        .unwrap();
    assert!(e.contains("unknown: 'pink' is not a category"), "{e}");
    let mut plain = model(&[], "round");
    plain["inputs"][0]["unknown"] = json!({"default": 0});
    assert!(
        Plan::parse(&plain)
            .err()
            .unwrap()
            .contains("`unknown` needs `categories`")
    );
}

#[test]
fn half_even_rounding() {
    let rule = ["IF x IS hi THEN r IS t"];
    // Degree x / 10, ×100: x = 0.25 gives 2.5, x = 0.45 gives 4.5.
    assert_eq!(run(&model(&rule, "halfEven"), &[0.25])[0], 2.0); // 2.5 → 2
    assert_eq!(run(&model(&rule, "round"), &[0.25])[0], 3.0); // 2.5 → 3
    assert_eq!(run(&model(&rule, "halfEven"), &[0.45])[0], 4.0); // 4.5 → 4
}

#[test]
fn a_list_also_gives_its_degrees() {
    let mut m = listed(json!({"columns": ["n"], "rows": []}));
    m["outputs"][0]["degreesAs"] = json!("r_all");
    let plan = Plan::parse(&m).unwrap();
    let names = Names::new(&plan.fields().iter().cloned().map(Some).collect::<Vec<_>>());
    let record = crate::fixtures::input(json!({"x": 10}));
    let values = inputs(&plan, &names, &[record]).unwrap();
    let mut out = vec![f64::NAN; plan.width()];
    plan.evaluate(&values, &mut out);
    let layout = Layout::new(&plan, false);
    let value = crate::fixtures::output(&layout.record.of(layout.values(&out).into_iter()));
    assert_eq!(
        value,
        json!({"r": [
            {"term": "t", "degree": 30.0, "index": 0, "data": {}},
            {"term": "u", "degree": 90.0, "index": 1, "data": {}}
        ], "r_all": {"t": 30.0, "u": 90.0, "v": 0.0}})
    );
    m["outputs"][0]["degreesAs"] = json!("r");
    let e = Plan::parse(&m).err().unwrap();
    assert!(e.contains("degreesAs: output 'r' twice"), "{e}");
    m["outputs"][0]["degreesAs"] = json!("fired");
    let e = Plan::parse(&m).err().unwrap();
    assert!(
        e.contains("degreesAs: output name 'fired' is reserved"),
        "{e}"
    );
}
