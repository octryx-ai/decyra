//! The value without rows (`onEmpty`), the stored type (`type`, `round`,
//! `clamp`), values that are no number (`nonNumber`) and the text of
//! numbers (`numberText`). Rows: the synthetic history of `tests.rs`.

use serde_json::{Value, json};

use super::{evaluate, run};
use crate::matrix_filter::Plan;

/// The outputs of one filter that passes no row.
fn empty(outputs: &Value) -> serde_json::Map<String, Value> {
    run(json!({"when": [[{"column": "kind", "op": "eq", "value": "none"}]], "outputs": outputs}))
}

#[test]
fn on_empty() {
    let out = empty(&json!([
        {"name": "kept", "op": "count", "onEmpty": "keep"},
        {"name": "flag", "op": "signal", "onEmpty": "false"},
        {"name": "zero", "op": "mean", "column": "amount", "onEmpty": "zero"},
        {"name": "sum", "op": "sum", "column": "amount", "onEmpty": "default", "default": -1},
        {"name": "plain", "op": "signal"}
    ]));
    assert!(!out.contains_key("kept"));
    assert_eq!(out["flag"], json!(false));
    assert_eq!(out["zero"], json!(0.0));
    assert_eq!(out["sum"], json!(-1.0));
    assert_eq!(out["plain"], json!(false));
    // Rows that pass: `onEmpty` plays no part.
    let out = run(json!({"outputs": [{"name": "n", "op": "count", "onEmpty": "keep"}]}));
    assert_eq!(out["n"], json!(4.0));
}

#[test]
fn stored_types() {
    let food = |o: Value| {
        let o = json!([o]);
        let out =
            run(json!({"when": [[{"column": "kind", "op": "eq", "value": "food"}]], "outputs": o}));
        out.into_iter().next().unwrap().1
    };
    let mean = |extra: Value| {
        let mut o = json!({"name": "m", "op": "mean", "column": "amount"});
        o.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        food(o)
    };
    // The mean of the food rows is (50 + 9.5) / 2 = 29.75.
    assert_eq!(mean(json!({"type": "int"})), json!(29)); // truncated
    assert_eq!(mean(json!({"type": "int", "round": "round"})), json!(30));
    assert_eq!(
        mean(json!({"type": "float", "round": "floor"})),
        json!(29.0)
    );
    assert_eq!(mean(json!({"type": "int", "clamp": [0, 25]})), json!(25));
    assert_eq!(mean(json!({"type": "bool"})), json!(true));
    assert_eq!(
        food(json!({"name": "s", "op": "signal", "type": "int"})),
        json!(1)
    );
    // `min` over a text column is NaN: an int NaN is null.
    assert_eq!(
        food(json!({"name": "k", "op": "min", "column": "kind", "type": "int"})),
        Value::Null
    );
    // The value without rows is typed too.
    let out = empty(
        &json!([{"name": "z", "op": "mean", "column": "amount", "onEmpty": "zero", "type": "int"}]),
    );
    assert_eq!(out["z"], json!(0));
}

#[test]
fn type_errors() {
    let err = |o: Value| {
        Plan::parse(&json!({"filters": [{"outputs": [o]}]}))
            .err()
            .unwrap()
    };
    let e = err(json!({"name": "a", "op": "count", "round": "floor"}));
    assert!(e.contains("`round` and `clamp` need `type`"), "{e}");
    let e = err(json!({"name": "a", "op": "text", "column": "x", "type": "int"}));
    assert!(
        e.contains("`type` goes with aggregates that give one value"),
        "{e}"
    );
    let e = err(json!({"name": "a", "op": "count", "previous": "x"}));
    assert!(e.contains("`previous` goes with `onEmpty: keep`"), "{e}");
    let e = err(json!({"name": "a", "op": "count", "type": "int", "clamp": [2, 1]}));
    assert!(e.contains("`clamp` must be"), "{e}");
}

#[test]
fn non_numbers_and_number_text() {
    let rows = crate::fixtures::input(json!([
        {"x": 5, "t": 0.000_01}, {"x": "abc", "t": 1e16}, {"t": 2.5}
    ]));
    let model = |non: &str, text: &str| {
        json!({"nonNumber": non, "numberText": text, "filters": [
        {"outputs": [{"name": "min", "op": "min", "column": "x"},
                     {"name": "text", "op": "text", "column": "t"}]},
        {"when": [[{"column": "x", "op": "eq", "value": 0, "compare": "number"}]],
         "outputs": [{"name": "zeros", "op": "count"}]}]})
    };
    let out = evaluate(
        &Plan::parse(&model("nan", "shortest")).unwrap(),
        &rows,
        &json!({}),
    );
    assert_eq!(out["min"], json!(5.0)); // "abc" and the missing cell skipped
    assert_eq!(out["text"], json!("0.00001,10000000000000000,2.5"));
    assert_eq!(out["zeros"], json!(0.0));
    let out = evaluate(
        &Plan::parse(&model("zero", "python")).unwrap(),
        &rows,
        &json!({}),
    );
    assert_eq!(out["min"], json!(0.0)); // "abc" and the missing cell count as 0
    assert_eq!(out["text"], json!("1e-05,1e+16,2.5"));
    assert_eq!(out["zeros"], json!(2.0));
}
