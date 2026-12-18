//! Filters that scan the rows an earlier filter selected (`rows:
//! "@name"`): sub-lists of records and of lists with `columns`, chains,
//! an empty sub-list, and the load errors. Rows: the synthetic history of
//! `tests.rs` (amounts 50, 120.5, 9.5, 300; kinds food, fuel, food, travel).

use serde_json::{Value, json};

use super::{evaluate, rows};
use crate::matrix_filter::Plan;

fn run(model: &Value) -> serde_json::Map<String, Value> {
    evaluate(&Plan::parse(model).unwrap(), &rows(), &json!({}))
}

fn when(column: &str, op: &str, value: f64) -> Value {
    json!([[{"column": column, "op": op, "value": value, "compare": "number"}]])
}

#[test]
fn a_sub_list_then_aggregates_over_it() {
    let model = json!({"filters": [
        {"when": when("amount", "gt", 20.0), "outputs": [{"name": "big", "op": "rows"}]},
        {"rows": "@big", "when": [[{"column": "kind", "op": "ne", "value": "fuel"}]],
         "outputs": [{"name": "n", "op": "count"}, {"name": "sum", "op": "sum", "column": "amount"},
                     {"name": "shops", "op": "distinct", "column": "shop"},
                     {"name": "at", "op": "rowNumbers"}]},
        {"rows": "@big", "scan": "last", "count": 1,
         "outputs": [{"name": "lastSum", "op": "sum", "column": "amount"}]},
        {"rows": "@big", "outputs": [{"name": "all", "op": "sum", "column": "amount"}]}]});
    let out = run(&model);
    // `big`: the rows with amounts 50, 120.5, 300; without fuel: 50, 300.
    assert_eq!(out["n"], json!(2.0));
    assert_eq!(out["sum"], json!(350.0));
    assert_eq!(out["shops"], json!(2.0));
    assert_eq!(out["at"], json!([1, 3])); // numbered in the sub-list
    assert_eq!(out["lastSum"], json!(300.0));
    assert_eq!(out["all"], json!(470.5));
}

#[test]
fn a_chain_of_two_sub_lists() {
    let model = json!({"filters": [
        {"when": when("amount", "gt", 20.0), "outputs": [{"name": "big", "op": "rows"}]},
        {"rows": "@big", "when": when("ts", "ge", 500.0),
         "outputs": [{"name": "recentBig", "op": "rows"}]},
        {"rows": "@recentBig", "when": [[{"column": "kind", "op": "eq", "value": "food"}]],
         "outputs": [{"name": "n", "op": "count"}, {"name": "sum", "op": "sum", "column": "amount"},
                     {"name": "row", "op": "lastRow"}, {"name": "picked", "op": "rows"}]}]});
    let out = run(&model);
    // big: ts 1000, 900, 100; recent of those: 1000, 900; food: ts 1000.
    assert_eq!(out["recentBig"].as_array().unwrap().len(), 2);
    assert_eq!(out["n"], json!(1.0));
    assert_eq!(out["sum"], json!(50.0));
    assert_eq!(out["row"], json!(1));
    assert_eq!(out["picked"][0]["shop"], json!("Grocer A"));
}

#[test]
fn an_empty_or_kept_producer_gives_no_rows() {
    let model = |sel: Value| {
        json!({"filters": [
            {"when": [[{"column": "kind", "op": "eq", "value": "none"}]], "outputs": [sel]},
            {"rows": "@sel", "outputs": [{"name": "n", "op": "count"},
                                         {"name": "d", "op": "count", "onEmpty": "default", "default": -1}]}]})
    };
    let out = run(&model(
        json!({"name": "sel", "op": "rows", "onEmpty": "keep"}),
    ));
    assert!(!out.contains_key("sel"));
    assert_eq!(out["n"], json!(0.0));
    assert_eq!(out["d"], json!(-1.0));
    // With `previous` the value before the step is written, yet the
    // later filter scans the rows the producer selected: none.
    let kept = json!({"name": "sel", "op": "rows", "onEmpty": "keep", "previous": "before"});
    let plan = Plan::parse(&model(kept)).unwrap();
    let out = evaluate(&plan, &rows(), &json!({"before": [{"amount": 1}]}));
    assert_eq!(out["sel"], json!([{"amount": 1}]));
    assert_eq!(out["n"], json!(0.0));
}

#[test]
fn a_sub_list_of_lists_keeps_the_columns() {
    let model = json!({"columns": ["ts", "amount", "kind"], "filters": [
        {"when": [[{"column": "kind", "op": "eq", "value": "a"}]],
         "outputs": [{"name": "sel", "op": "rows"}]},
        {"rows": "@sel", "when": when("amount", "gt", 15.0),
         "outputs": [{"name": "sum", "op": "sum", "column": "amount"},
                     {"name": "ts", "op": "values", "column": "ts"},
                     {"name": "picked", "op": "rows"}]}]});
    let rows = json!([[1, 10, "a"], [2, 20, "b"], [3, 30, "a"], [4, 40, "a"]]);
    let rows = crate::fixtures::input(rows);
    let out = evaluate(&Plan::parse(&model).unwrap(), &rows, &json!({}));
    assert_eq!(out["sum"], json!(70.0)); // 30 + 40
    assert_eq!(out["ts"], json!([3, 4]));
    assert_eq!(out["picked"], json!([[3, 30, "a"], [4, 40, "a"]]));
}

#[test]
fn sub_list_errors() {
    let err = |filters: Value| Plan::parse(&json!({"filters": filters})).err().unwrap();
    let rows = |name: &str| json!({"name": name, "op": "rows"});
    let e = err(json!([{"rows": "@a", "outputs": [rows("a")]}]));
    assert!(
        e.contains("filter 0: rows: '@a' is an output of this or a later filter"),
        "{e}"
    );
    let e = err(json!([{"rows": "@b", "outputs": [rows("a")]}, {"outputs": [rows("b")]}]));
    assert!(
        e.contains("filter 0: rows: '@b' is an output of this or a later filter"),
        "{e}"
    );
    let e = err(json!([{"outputs": [rows("a")]}, {"rows": "@zz", "outputs": [rows("b")]}]));
    assert!(e.contains("filter 1: rows: no output '@zz'"), "{e}");
    let count = json!({"name": "n", "op": "count"});
    let e = err(json!([{"outputs": [count]}, {"rows": "@n", "outputs": [rows("b")]}]));
    assert!(
        e.contains("filter 1: rows: '@n' is no output with op `rows`"),
        "{e}"
    );
    let e = Plan::parse(&json!({"lists": [{"name": "@a"}], "filters": []}))
        .err()
        .unwrap();
    assert!(e.contains("starts with '@'"), "{e}");
}
