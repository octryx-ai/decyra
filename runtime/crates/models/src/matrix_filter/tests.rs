//! Unit tests of `matrix_filter`: conditions (numbers, text, case,
//! wildcards, lists, differences, categories), scan modes, aggregates and
//! load errors. Rows are a synthetic purchase history, newest first.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::{Value, json};

use super::Plan;

mod chain;
mod defaults;
mod native;
mod query;
mod types;
mod within;

fn rows() -> Dynamic {
    let rows = json!([
        {"ts": 1000, "amount": 50, "shop": "Grocer A", "kind": "food"},
        {"ts": 900, "amount": 120.5, "shop": "Fuel Stop", "kind": "fuel"},
        {"ts": 400, "amount": 9.5, "shop": "grocer b", "kind": "food"},
        {"ts": 100, "amount": 300, "shop": "Air Line", "kind": "travel"}
    ]);
    crate::fixtures::input(rows)
}

/// The outputs of one filter by name; `now` = 1000, `limit` = 100,
/// `kinds` = [food, travel] as fields of `from`.
fn run(filter: Value) -> serde_json::Map<String, Value> {
    run_on(&rows(), filter)
}

#[allow(clippy::needless_pass_by_value)] // `json!` literals read best inline
fn run_on(rows: &Dynamic, filter: Value) -> serde_json::Map<String, Value> {
    let plan = Plan::parse(&json!({"filters": [filter]})).unwrap();
    let from = json!({"now": 1000, "limit": 100, "kinds": ["food", "travel"]});
    evaluate(&plan, rows, &from)
}

/// The written outputs of a plan by name, the fields read from `from`.
fn evaluate(plan: &Plan, rows: &Dynamic, from: &Value) -> serde_json::Map<String, Value> {
    let vars: Vec<Option<Dynamic>> = (plan.fields().iter())
        .map(|f| f.as_ref().map(|f| crate::fixtures::input(&from[f])))
        .collect();
    let values = plan.evaluate(rows, vars).unwrap();
    (plan.names().iter().cloned())
        .zip(values)
        .filter_map(|(n, v)| Some((n, crate::fixtures::output(&v?))))
        .collect()
}

#[allow(clippy::needless_pass_by_value)]
fn count(when: Value) -> f64 {
    run(json!({"when": when, "outputs": [{"name": "n", "op": "count"}]}))["n"]
        .as_f64()
        .unwrap()
}

#[test]
fn numbers_texts_and_groups() {
    let c = |cond: Value| count(json!([[cond]]));
    assert_eq!(
        c(json!({"column": "amount", "op": "gt", "value": 50, "compare": "number"})),
        2.0
    );
    assert_eq!(
        c(json!({"column": "amount", "op": "le", "field": "limit", "compare": "number"})),
        2.0
    );
    assert_eq!(
        c(json!({"column": "kind", "op": "eq", "value": "food"})),
        2.0
    );
    assert_eq!(
        c(json!({"column": "kind", "op": "ne", "value": "food"})),
        2.0
    );
    assert_eq!(
        c(json!({"column": "shop", "op": "beginsWith", "value": "grocer", "ignoreCase": true})),
        2.0
    );
    assert_eq!(
        c(json!({"column": "shop", "op": "contains", "value": "Stop"})),
        1.0
    );
    assert_eq!(
        c(json!({"column": "shop", "op": "notContains", "value": "r"})),
        1.0
    ); // "Fuel Stop"
    assert_eq!(
        c(json!({"column": "shop", "op": "endsWith", "value": "Line"})),
        1.0
    );
    assert_eq!(
        c(
            json!({"column": "shop", "op": "eq", "value": "grocer*", "wildcards": "star", "ignoreCase": true})
        ),
        2.0
    );
}

#[test]
fn lists_and_wildcards() {
    let c = |cond: Value| count(json!([[cond]]));
    assert_eq!(
        c(json!({"column": "kind", "op": "in", "field": "kinds"})),
        3.0
    );
    assert_eq!(
        c(json!({"column": "kind", "op": "notIn", "values": ["food"]})),
        2.0
    );
}

#[test]
fn text_order_and_groups() {
    let c = |cond: Value| count(json!([[cond]]));
    // Text order is byte order: only "9.5" > "50" ("120.5", "300" are less).
    assert_eq!(
        c(json!({"column": "amount", "op": "gt", "value": "50"})),
        1.0
    );
    // A group holds when all its conditions do; the filter when one group does.
    let food_or_big = json!([
        [{"column": "kind", "op": "eq", "value": "food"}, {"column": "amount", "op": "ge", "value": 50, "compare": "number"}],
        [{"column": "amount", "op": "gt", "value": 200, "compare": "number"}]
    ]);
    assert_eq!(count(food_or_big), 2.0);
    assert_eq!(count(json!([])), 4.0); // no group: every row
}

#[test]
fn differences_to_a_field() {
    let c = |pre: &str, op: &str, v: f64| {
        count(json!([[{"column": "ts", "pre": pre, "of": "now", "op": op, "value": v}]]))
    };
    assert_eq!(c("posDiff", "le", 600.0), 3.0); // now - ts: 0, 100, 600, 900
    assert_eq!(c("absDiff", "lt", 100.0), 1.0);
    // posDiff is never below 0: ts after `now` counts as 0.
    let late = crate::fixtures::input(json!([{"ts": 1500}]));
    let f = json!({"when": [[{"column": "ts", "pre": "posDiff", "of": "now", "op": "eq", "value": 0}]],
                   "outputs": [{"name": "n", "op": "count"}]});
    assert_eq!(run_on(&late, f)["n"], json!(1.0));
}

#[test]
fn category_positions() {
    let cond = json!({"column": "kind", "op": "eq", "value": "1", "categories": ["food", "fuel", "travel"]});
    assert_eq!(count(json!([[cond]])), 1.0); // position 1 = fuel
    let by_name =
        json!({"column": "kind", "op": "eq", "value": "fuel", "categories": ["food", "fuel"]});
    assert_eq!(count(json!([[by_name]])), 1.0);
}

#[test]
fn scan_modes() {
    let food = json!([[{"column": "kind", "op": "eq", "value": "food"}]]);
    let n = |scan: &str, k: usize| {
        let f = json!({"when": food, "scan": scan, "count": k,
                       "outputs": [{"name": "n", "op": "count"}, {"name": "r", "op": "rowNumbers"}]});
        let out = run(f);
        (out["n"].as_f64().unwrap(), out["r"].clone())
    };
    assert_eq!(n("first", 2), (1.0, json!([1]))); // rows 1-2
    assert_eq!(n("first", 0), (2.0, json!([1, 3])));
    assert_eq!(n("last", 2), (1.0, json!([3]))); // rows 3-4
    assert_eq!(n("stopAfter", 1), (1.0, json!([1])));
    assert_eq!(n("stopAfter", 0), (2.0, json!([1, 3])));
    assert_eq!(n("first", 10), (2.0, json!([1, 3])));
}

#[test]
fn aggregates() {
    let out = run(json!({"outputs": [
        {"name": "sum", "op": "sum", "column": "amount"},
        {"name": "bounded", "op": "boundedSum", "column": "amount", "bounds": [0, 255]},
        {"name": "min", "op": "min", "column": "amount"},
        {"name": "max", "op": "max", "column": "amount"},
        {"name": "mean", "op": "mean", "column": "amount"},
        {"name": "sd", "op": "stddev", "column": "amount"},
        {"name": "sds", "op": "stddev", "column": "amount", "variance": "sample"},
        {"name": "z", "op": "zscore", "column": "ts", "field": "now"},
        {"name": "distinct", "op": "distinct", "column": "kind"},
        {"name": "last", "op": "last", "column": "shop"},
        {"name": "text", "op": "text", "column": "kind", "separator": "|"},
        {"name": "lastRow", "op": "lastRow"},
        {"name": "signal", "op": "signal"}
    ]}));
    let close = |k: &str, want: f64| {
        let got = out[k].as_f64().unwrap();
        assert!((got - want).abs() < 1e-12, "{k}: got {got}, want {want}");
    };
    close("sum", 480.0); // 50 + 120.5 + 9.5 + 300
    close("bounded", 255.0);
    close("min", 9.5);
    close("max", 300.0);
    close("mean", 120.0);
    // Deviations from 120: -70, 0.5, -110.5, 180; squares sum 49'510.5.
    close("sd", (49_510.5_f64 / 4.0).sqrt());
    close("sds", (49_510.5_f64 / 3.0).sqrt());
    // ts: mean 600, squares 160'000 + 90'000 + 40'000 + 250'000 = 540'000.
    close("z", 400.0 / (540_000.0_f64 / 4.0).sqrt());
    close("distinct", 3.0);
    assert_eq!(out["last"], json!("Air Line"));
    assert_eq!(out["text"], json!("food|fuel|food|travel"));
    assert_eq!(out["lastRow"], json!(4));
    assert_eq!(out["signal"], json!(true));
}

#[test]
fn no_row_gives_defaults() {
    let out = run(
        json!({"when": [[{"column": "kind", "op": "eq", "value": "none"}]], "outputs": [
            {"name": "n", "op": "count"},
            {"name": "sum", "op": "sum", "column": "amount"},
            {"name": "min", "op": "min", "column": "amount", "default": -1},
            {"name": "mean", "op": "mean", "column": "amount"},
            {"name": "rows", "op": "rows"},
            {"name": "text", "op": "text", "column": "kind"},
            {"name": "signal", "op": "signal"}
        ]}),
    );
    assert_eq!(out["n"], json!(0.0));
    assert_eq!(out["sum"], json!(0.0));
    assert_eq!(out["min"], json!(-1.0));
    assert_eq!(out["mean"], Value::Null);
    assert_eq!(out["rows"], json!([]));
    assert_eq!(out["text"], json!(""));
    assert_eq!(out["signal"], json!(false));
}

#[test]
fn rows_as_lists_with_columns() {
    let rows = crate::fixtures::input(json!([[1, "a"], [2, "b"], [3, "a"]]));
    let plan = Plan::parse(&json!({"columns": ["n", "tag"], "filters": [{
        "when": [[{"column": "tag", "op": "eq", "value": "a"}]],
        "outputs": [{"name": "sum", "op": "sum", "column": "n"}, {"name": "rows", "op": "rows"}]}]}))
    .unwrap();
    let out = plan.evaluate(&rows, Vec::new()).unwrap();
    assert!((out[0].as_ref().unwrap().as_float().unwrap() - 4.0).abs() < f64::EPSILON);
    assert_eq!(out[1].clone().unwrap().into_array().unwrap().len(), 2);
}

#[test]
fn load_errors() {
    let err = |filter: Value| Plan::parse(&json!({"filters": [filter]})).err().unwrap();
    let e = err(json!({"outputs": [{"name": "s", "op": "sum"}]}));
    assert!(
        e.contains("filter 0: output 's': `column` goes with"),
        "{e}"
    );
    let e = err(json!({"outputs": [{"name": "b", "op": "boundedSum", "column": "x"}]}));
    assert!(e.contains("needs `bounds`"), "{e}");
    let e = err(json!({"outputs": [{"name": "z", "op": "zscore", "column": "x"}]}));
    assert!(e.contains("`field` goes with `zscore`"), "{e}");
    let e = err(json!({"when": [[{"column": "x", "op": "eq"}]], "outputs": []}));
    assert!(e.contains("one of `value`"), "{e}");
    let e = err(
        json!({"when": [[{"column": "x", "op": "eq", "value": 1, "pre": "absDiff"}]], "outputs": []}),
    );
    assert!(e.contains("`of` goes with"), "{e}");
    let e = err(json!({"outputs": [{"name": "n", "op": "count"}, {"name": "n", "op": "signal"}]}));
    assert!(e.contains("not unique"), "{e}");
    let e = err(json!({"outputs": [], "colour": 1}));
    assert!(e.contains("colour"), "{e}");
}
