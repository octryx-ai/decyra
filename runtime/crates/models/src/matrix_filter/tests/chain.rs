//! Filters that read earlier outputs (`@name`), named row lists, and an
//! output kept with its previous value. Rows: the synthetic history of
//! `tests.rs` (amounts 50, 120.5, 9.5, 300; kinds food, fuel, food, travel).

use serde_json::{Value, json};

use super::{evaluate, rows};
use crate::matrix_filter::Plan;

fn run(model: &Value, from: &Value) -> serde_json::Map<String, Value> {
    evaluate(&Plan::parse(model).unwrap(), &rows(), from)
}

#[test]
fn later_filters_read_earlier_outputs() {
    let model = json!({"filters": [
        {"when": [[{"column": "kind", "op": "eq", "value": "food"}]],
         "outputs": [{"name": "avgFood", "op": "mean", "column": "amount"},
                     {"name": "lastTs", "op": "last", "column": "ts"}]},
        {"when": [[{"column": "amount", "op": "gt", "field": "@avgFood", "compare": "number"}]],
         "outputs": [{"name": "above", "op": "count"}]},
        {"when": [[{"column": "ts", "pre": "absDiff", "of": "@lastTs", "op": "le", "value": 500},
                   {"column": "amount", "op": "gt", "field": "@above", "compare": "number"}]],
         "outputs": [{"name": "near", "op": "count"},
                     {"name": "z", "op": "zscore", "column": "amount", "field": "@avgFood"}]}
    ]});
    let out = run(&model, &json!({}));
    assert_eq!(out["avgFood"], json!(29.75)); // (50 + 9.5) / 2
    assert_eq!(out["above"], json!(3.0)); // 50, 120.5, 300 > 29.75
    // |ts - 400| <= 500: ts 900, 400, 100 (amounts 120.5, 9.5, 300), all > 3.
    assert_eq!(out["near"], json!(3.0));
    // z of 29.75 against those amounts: mean 430 / 3, population sd.
    let mean = 430.0 / 3.0;
    let var = [120.5_f64, 9.5, 300.0]
        .iter()
        .map(|x| (x - mean) * (x - mean))
        .sum::<f64>()
        / 3.0;
    let z = out["z"].as_f64().unwrap();
    assert!((z - (29.75 - mean) / var.sqrt()).abs() < 1e-12, "{z}");
}

#[test]
fn chained_reads_are_checked_in_order() {
    let err = |filters: Value| Plan::parse(&json!({"filters": filters})).err().unwrap();
    let count = |name: &str| json!({"name": name, "op": "count"});
    let reads = |field: &str| json!([[{"column": "amount", "op": "eq", "field": field}]]);
    let e = err(json!([{"when": reads("@n"), "outputs": [count("n")]}]));
    assert!(
        e.contains("filter 0: '@n' is no output of an earlier filter"),
        "{e}"
    );
    let e = err(json!([{"when": reads("@m"), "outputs": [count("n")]}, {"outputs": [count("m")]}]));
    assert!(e.contains("'@m' is no output"), "{e}");
    let ok = json!({"filters": [{"outputs": [count("n")]}, {"when": reads("@n"), "outputs": [count("m")]}]});
    let plan = Plan::parse(&ok).unwrap();
    assert!(!plan.reads_from());
    assert_eq!(plan.fields(), vec![None]);
}

#[test]
fn named_lists() {
    let model = json!({
        "lists": [{"name": "buys"}, {"name": "pairs", "columns": ["n", "tag"]}],
        "filters": [
            {"rows": "buys", "when": [[{"column": "kind", "op": "eq", "value": "food"}]],
             "outputs": [{"name": "food", "op": "count"}]},
            {"rows": "pairs", "when": [[{"column": "tag", "op": "eq", "value": "a"}]],
             "outputs": [{"name": "sumA", "op": "sum", "column": "n"}]}]});
    let plan = Plan::parse(&model).unwrap();
    let rows = crate::fixtures::input(json!({
        "buys": [{"kind": "food"}, {"kind": "fuel"}, {"kind": "food"}],
        "pairs": [[1, "a"], [2, "b"], [4, "a"]]}));
    let out = evaluate(&plan, &rows, &json!({}));
    assert_eq!(out["food"], json!(2.0));
    assert_eq!(out["sumA"], json!(5.0)); // 1 + 4
    let missing = crate::fixtures::input(json!({"buys": []}));
    let out = evaluate(&plan, &missing, &json!({}));
    assert_eq!(
        (out["food"].clone(), out["sumA"].clone()),
        (json!(0.0), json!(0.0))
    );
    let list = crate::fixtures::input(json!([]));
    let e = plan.evaluate(&list, Vec::new()).err().unwrap();
    assert!(
        e.contains("rows: expected a record of the named lists"),
        "{e}"
    );
}

#[test]
fn named_list_errors() {
    let err = |model: Value| Plan::parse(&model).err().unwrap();
    let out = json!([{"name": "n", "op": "count"}]);
    let e = err(json!({"lists": [{"name": "a"}], "filters": [{"outputs": out}]}));
    assert!(e.contains("every filter names its `rows`"), "{e}");
    let e = err(json!({"filters": [{"rows": "a", "outputs": out}]}));
    assert!(e.contains("`rows` names a list of `lists`"), "{e}");
    let e = err(json!({"lists": [{"name": "a"}], "filters": [{"rows": "b", "outputs": out}]}));
    assert!(e.contains("no list 'b'"), "{e}");
    let e = err(json!({"columns": ["x"], "lists": [{"name": "a"}], "filters": []}));
    assert!(e.contains("each list declares its `columns`"), "{e}");
    let e = err(json!({"lists": [{"name": "a"}, {"name": "a"}], "filters": []}));
    assert!(
        e.contains("list 'a': the name is empty, starts with '@' or is not unique"),
        "{e}"
    );
}

#[test]
fn kept_output_and_its_previous_value() {
    let model = |previous: Option<&str>| {
        let mut last =
            json!({"name": "lastKind", "op": "last", "column": "kind", "onEmpty": "keep"});
        if let Some(p) = previous {
            last["previous"] = json!(p);
        }
        json!({"filters": [
            {"when": [[{"column": "kind", "op": "eq", "value": "none"}]], "outputs": [last]},
            {"when": [[{"column": "kind", "op": "eq", "field": "@lastKind"}]],
             "outputs": [{"name": "same", "op": "count"}]}]})
    };
    // No row passes the first filter: `lastKind` keeps the field `prevKind`.
    let out = run(&model(Some("prevKind")), &json!({"prevKind": "fuel"}));
    assert_eq!(out["lastKind"], json!("fuel"));
    assert_eq!(out["same"], json!(1.0)); // one fuel row
    // Without `previous` the value is not written, the later read is missing.
    let out = run(&model(None), &json!({}));
    assert!(!out.contains_key("lastKind"));
    assert_eq!(out["same"], json!(0.0));
}
