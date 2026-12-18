//! Native matrices as rows: the same results as the history as records,
//! columns found by name in the matrix's spec (the model's `columns` only
//! where the spec lacks a name), and `rows` outputs as lists of cells.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
#[cfg(feature = "legacy-rhai")]
use decyra_values::matrix::{Matrix, MatrixSpec};
use serde_json::{Value, json};

use super::{evaluate, rows};
use crate::matrix_filter::Plan;

/// The history of `tests.rs` as a native matrix; columns in another
/// order than any model declares them.
fn history() -> Dynamic {
    #[cfg(feature = "legacy-rhai")]
    let spec = MatrixSpec::parse(&json!({"columns": [
        {"name": "kind", "type": "text"}, {"name": "shop", "type": "text"},
        {"name": "amount", "type": "float"}, {"name": "ts", "type": "int"}]}))
    .unwrap();
    let cells = |kind: &str, shop: &str, amount: f64, ts: f64| {
        vec![
            kind.into(),
            shop.into(),
            Dynamic::from_float(amount),
            Dynamic::from_float(ts),
        ]
    };
    let rows = [
        cells("food", "Grocer A", 50.0, 1000.0),
        cells("fuel", "Fuel Stop", 120.5, 900.0),
        cells("food", "grocer b", 9.5, 400.0),
        cells("travel", "Air Line", 300.0, 100.0),
    ];
    #[cfg(not(feature = "legacy-rhai"))]
    {
        native_matrix(rows)
    }
    #[cfg(feature = "legacy-rhai")]
    Dynamic::from(Matrix::of_rows(spec, rows.iter().map(Vec::as_slice)))
}

fn model() -> Value {
    json!({"filters": [
        {"when": [[{"column": "kind", "op": "eq", "value": "food"}]],
         "outputs": [{"name": "n", "op": "count"}, {"name": "sum", "op": "sum", "column": "amount"},
                     {"name": "last", "op": "last", "column": "ts"},
                     {"name": "picked", "op": "rows"}]},
        {"when": [[{"column": "amount", "op": "gt", "field": "@sum", "compare": "number"}]],
         "outputs": [{"name": "above", "op": "count"}]}]})
}

#[test]
fn a_matrix_reads_as_its_rows() {
    let plan = Plan::parse(&model()).unwrap();
    let out = evaluate(&plan, &history(), &json!({}));
    assert_eq!(out["n"], json!(2.0));
    assert_eq!(out["sum"], json!(59.5));
    assert_eq!(out["last"], json!(400.0));
    assert_eq!(out["above"], json!(2.0)); // 120.5, 300
    assert_eq!(
        out["picked"],
        json!([
            ["food", "Grocer A", 50.0, 1000.0],
            ["food", "grocer b", 9.5, 400.0]
        ])
    );
    let records = evaluate(&plan, &rows(), &json!({}));
    for name in ["n", "sum", "last", "above"] {
        assert_eq!(out[name].as_f64(), records[name].as_f64(), "{name}");
    }
    // Twice with the same spec: the positions are found once and reused.
    assert_eq!(evaluate(&plan, &history(), &json!({}))["sum"], json!(59.5));
}

#[test]
fn named_matrices_and_declared_positions() {
    let model = json!({
        "lists": [{"name": "h", "columns": ["k", "s", "a", "t"]}],
        "filters": [{"rows": "h", "when": [[{"column": "k", "op": "eq", "value": "travel"}]],
                     "outputs": [{"name": "ts", "op": "last", "column": "ts"},
                                 {"name": "a", "op": "sum", "column": "a"}]}]});
    let plan = Plan::parse(&model).unwrap();
    #[cfg(not(feature = "legacy-rhai"))]
    let named = {
        let mut r = decyra_values::native::Record::default();
        r.set("h", history());
        Dynamic::Record(r)
    };
    #[cfg(feature = "legacy-rhai")]
    let named = {
        let mut lists = rhai::Map::new();
        lists.insert("h".into(), history());
        Dynamic::from_map(lists)
    };
    let out = evaluate(&plan, &named, &json!({}));
    // `k` and `a` are no names of the spec: their declared positions 0
    // and 2; `ts` is found by name.
    assert_eq!(out["ts"], json!(100.0));
    assert_eq!(out["a"], json!(300.0));
}

#[test]
fn a_sub_list_of_a_matrix() {
    let model = json!({"filters": [
        {"when": [[{"column": "kind", "op": "eq", "value": "food"}]],
         "outputs": [{"name": "food", "op": "rows"}]},
        {"rows": "@food", "when": [[{"column": "amount", "op": "gt", "value": 20, "compare": "number"}]],
         "outputs": [{"name": "sum", "op": "sum", "column": "amount"},
                     {"name": "ts", "op": "last", "column": "ts"},
                     {"name": "picked", "op": "rows"}]}]});
    let out = evaluate(&Plan::parse(&model).unwrap(), &history(), &json!({}));
    // food: amounts 50 and 9.5; above 20: 50 at ts 1000.
    assert_eq!(out["sum"], json!(50.0));
    assert_eq!(out["ts"], json!(1000.0));
    assert_eq!(out["picked"], json!([["food", "Grocer A", 50.0, 1000.0]]));
}

#[cfg(not(feature = "legacy-rhai"))]
fn native_matrix(rows: [Vec<Dynamic>; 4]) -> Dynamic {
    use decyra_values::native::{Column, Matrix, ScalarType};
    let text = ScalarType::Text;
    let float = ScalarType::Float {
        min: None,
        max: None,
    };
    let columns = vec![
        Column::new("kind", text.clone(), None),
        Column::new("shop", text, None),
        Column::new("amount", float, None),
        Column::new(
            "ts",
            ScalarType::Int {
                min: f64::NEG_INFINITY,
                max: f64::INFINITY,
                round: decyra_values::native::Round::Truncate,
            },
            None,
        ),
    ];
    let mut m = Matrix::new(columns, rows.len()).unwrap();
    for row in rows {
        m.push(&row);
    }
    Dynamic::Matrix(m)
}
