//! `defaults: {filter, output}`: settings once for every filter and every
//! output; one's own setting wins; outputs that give rows or text take no
//! stored type from the defaults.

use serde_json::json;

use super::{evaluate, rows};
use crate::matrix_filter::Plan;

#[test]
fn defaults_fill_every_filter_and_output() {
    let model = json!({
        "defaults": {"filter": {"scan": "first", "count": 2}, "output": {"type": "int", "clamp": [0, 1]}},
        "filters": [
            {"outputs": [{"name": "n", "op": "count"}, {"name": "shops", "op": "text", "column": "shop"}]},
            {"count": 0, "outputs": [{"name": "all", "op": "count", "clamp": [0, 9]}]}
        ]
    });
    let plan = Plan::parse(&model).unwrap();
    let out = evaluate(&plan, &rows(), &json!({}));
    assert_eq!(out["n"], json!(1)); // 2 rows, clamped to 1 by the default
    assert_eq!(out["shops"], json!("Grocer A,Fuel Stop")); // a text output: no type, first 2 rows
    assert_eq!(out["all"], json!(4)); // its own count and clamp
    let wrong = json!({"defaults": {"filters": {}}, "filters": []});
    let Err(error) = Plan::parse(&wrong) else {
        panic!("`defaults.filters` loaded");
    };
    assert!(
        error.contains("`defaults` has `filter`, `output` and `byFunction`"),
        "{error}"
    );
}
