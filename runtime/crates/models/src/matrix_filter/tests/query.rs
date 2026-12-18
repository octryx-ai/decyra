//! The query form: lowered into today's form, so both forms of a filter
//! are the same model (canonical JSON equal) and give the same values.

use serde_json::{Value, json};

use super::{count, evaluate, rows};
use crate::matrix_filter::{Plan, canonical, lower};

fn same(query: &Value, today: &Value) {
    assert_eq!(
        canonical(&lower(query).unwrap()),
        canonical(&lower(today).unwrap())
    );
}

#[test]
fn one_filter_written_both_ways_is_the_same_model() {
    let today = json!({
        "lists": [{"name": "H"}],
        "filters": [{
            "rows": "H",
            "when": [
                [{"column": "ts", "op": "lt", "compare": "number", "field": "now"},
                 {"column": "kind", "op": "in", "values": ["food", "fuel"]},
                 {"column": "amount", "op": "gt", "compare": "number", "value": "10"}],
                [{"column": "ts", "op": "le", "pre": "posDiff", "of": "now", "value": "600"},
                 {"column": "shop", "op": "endsWith", "field": "suffix", "ignoreCase": true}]
            ],
            "scan": "last", "count": 3,
            "outputs": [
                {"name": "n", "op": "count", "type": "int", "round": "truncate", "clamp": [0.0, 255.0]},
                {"name": "low", "op": "min", "column": "amount", "type": "float", "onEmpty": "default", "default": 0},
                {"name": "spent", "op": "boundedSum", "column": "amount", "bounds": [0.0, 1000.0]}
            ]
        }]
    });
    let query = json!({
        "types": {"n": {"type": "int", "min": 0.0, "max": 255.0}, "low": {"type": "float"}},
        "lists": [{"name": "H"}],
        "H": [{
            "where": "(ts < $now AND kind IN (\"food\", \"fuel\") AND amount > 10) OR (POSDIFF($now, ts) <= 600 AND shop ENDS_WITH $suffix IGNORE_CASE)",
            "scan": "last", "count": 3,
            "outputs": {
                "n": "COUNT()",
                "low": {"is": "MIN(amount)", "onEmpty": "default"},
                "spent": "BOUNDED_SUM(amount, 0, 1000)"
            }
        }]
    });
    same(&query, &today);
    // Both forms load.
    Plan::parse(&query).unwrap();
    Plan::parse(&today).unwrap();
}

#[test]
fn not_or_and_turned_comparisons_read_as_today() {
    let both = |q: &str, w: Value| {
        let q = json!({"filters": [{"where": q, "outputs": {"n": "COUNT()"}}]});
        let t = json!({"filters": [{"when": w, "outputs": [{"name": "n", "op": "count"}]}]});
        same(&q, &t);
    };
    both(
        "NOT (kind = \"food\" OR amount >= 100)",
        json!([[{"column": "kind", "op": "ne", "value": "food"},
        {"column": "amount", "op": "lt", "compare": "number", "value": "100"}]]),
    );
    both(
        "100 < amount",
        json!([[{"column": "amount", "op": "gt", "compare": "number", "value": "100"}]]),
    );
    both(
        "shop NOT CONTAINS \"Air\"",
        json!([[{"column": "shop", "op": "notContains", "value": "Air"}]]),
    );
    both(
        "kind = \"f*\" WILDCARDS STAR",
        json!([[{"column": "kind", "op": "eq", "value": "f*", "wildcards": "star"}]]),
    );
    both(
        "NUMBER(kind) = $limit",
        json!([[{"column": "kind", "op": "eq", "compare": "number", "field": "limit"}]]),
    );
    assert_eq!(
        count(json!([[{"column": "kind", "op": "eq", "value": "food"}]])),
        2.0
    );
}

#[test]
fn the_query_form_runs_like_today() {
    let plan = Plan::parse(&json!({"filters": [{"where": "kind = \"food\" AND ts <= $now", "outputs": {"n": "COUNT()", "top": "MAX(amount)"}}]})).unwrap();
    let got = evaluate(&plan, &rows(), &json!({"now": 1000}));
    assert_eq!(got["n"], json!(2.0));
    assert_eq!(got["top"], json!(50.0));
}

#[test]
fn malformed_query_texts_are_refused() {
    for (text, wanted) in [
        ("kind == \"x\"", "where:"),
        ("kind = ", "ends too early"),
        ("$now = 1", "reads a column"),
        ("POSDIFF(ts, $now) < 5", "POSDIFF"),
        ("shop NOT BEGINS_WITH \"a\"", "NOT BEGINS_WITH"),
    ] {
        let model = json!({"filters": [{"where": text, "outputs": {"n": "COUNT()"}}]});
        let refused = lower(&model).unwrap_err();
        assert!(refused.contains(wanted), "{text}: {refused}");
    }
    let unknown = json!({"filters": [{"outputs": {"n": "MEDIAN(amount)"}}]});
    assert!(
        lower(&unknown)
            .unwrap_err()
            .contains("no output function MEDIAN")
    );
}

#[test]
fn len_of_a_column_compares_the_texts_length() {
    let q = json!({"filters": [{"where": "LEN(shop) <= 8", "outputs": {"n": "COUNT()"}}]});
    let t = json!({"filters": [{"when": [[{"column": "shop", "op": "le", "pre": "len", "value": "8"}]],
        "outputs": [{"name": "n", "op": "count"}]}]});
    same(&q, &t);
    let plan = Plan::parse(&q).unwrap();
    assert_eq!(evaluate(&plan, &rows(), &json!({}))["n"], json!(3.0));
}

#[test]
fn categories_include_defaults_and_resolve() {
    // CATEGORIES after a condition.
    let q = json!({"filters": [{"where": "kind = \"food\" CATEGORIES (\"food\", \"fuel\")", "outputs": {"n": "COUNT()"}}]});
    let t = json!({"filters": [{"when": [[{"column": "kind", "op": "eq", "value": "food", "categories": ["food", "fuel"]}]],
        "outputs": [{"name": "n", "op": "count"}]}]});
    same(&q, &t);
    // An include is refused (compiled models have none), as is an unresolved `use`.
    let inc = json!({"types": {"include": ["t.yaml"]}, "filters": []});
    assert!(lower(&inc).unwrap_err().contains("`include` is expanded"));
    let used = json!({"types": {"use": "card"}, "filters": []});
    assert!(
        lower(&used)
            .unwrap_err()
            .contains("type catalogues of the bundle")
    );
    // `defaults.output: {onEmpty: default}` gives the type's default like the output's own.
    let typed = json!({"types": {"low": {"type": "int", "default": 7, "round": "halfUp"}},
        "defaults": {"output": {"onEmpty": "default"}},
        "filters": [{"outputs": {"low": "MIN(amount)"}}]});
    let out = &lower(&typed).unwrap()["filters"][0]["outputs"][0];
    assert_eq!(out["default"], json!(7));
    assert_eq!(out["round"], json!("round"));
    // An int type's round without an output form is refused.
    let even = json!({"types": {"n": {"type": "int", "round": "halfEven"}}, "filters": [{"outputs": {"n": "COUNT()"}}]});
    assert!(lower(&even).unwrap_err().contains("halfEven"));
    // `resolve` fills the model's own defaults in.
    let resolved = crate::matrix_filter::resolve(&typed).unwrap();
    assert_eq!(
        resolved["filters"][0]["outputs"][0]["onEmpty"],
        json!("default")
    );
    assert!(resolved.get("defaults").is_none());
}

/// A row list takes its columns from the table type `types` declares for
/// its name: listed without `columns`, or not listed at all; written
/// `columns` win.
#[test]
fn a_list_takes_its_columns_from_its_table_type() {
    let table = json!({"type": "matrix", "spec": {"columns": [
        {"name": "ts", "type": "int"}, {"name": "kind", "type": "text"}]}});
    let filters = json!([{"where": "kind = \"food\"", "outputs": {"n": "COUNT()"}}]);
    let written = json!({"lists": [{"name": "H", "columns": ["ts", "kind"]}], "H": filters});
    let unlisted = json!({"types": {"H": table}, "H": filters});
    let bare = json!({"types": {"H": table}, "lists": [{"name": "H"}], "H": filters});
    same(&unlisted, &written);
    same(&bare, &written);
    let own = json!({"types": {"H": table}, "lists": [{"name": "H", "columns": ["kind", "ts"]}], "H": filters});
    let lowered = lower(&own).unwrap();
    assert_eq!(
        lowered["lists"],
        json!([{"name": "H", "columns": ["kind", "ts"]}])
    );
}

/// A time-span function in a `where` folds to its seconds, so it is the same
/// model as the number.
#[test]
fn a_time_span_in_where_folds_to_seconds() {
    let span = json!({"lists": [{"name": "H"}], "H": [{
        "where": "POSDIFF($now, ts) <= HOURS(12)", "outputs": {"n": "COUNT()"}}]});
    let number = json!({"lists": [{"name": "H"}], "H": [{
        "where": "POSDIFF($now, ts) <= 43200", "outputs": {"n": "COUNT()"}}]});
    same(&span, &number);
    // A decimal span and an unknown function.
    let half = json!({"lists": [{"name": "H"}], "H": [{
        "where": "POSDIFF($now, ts) <= HOURS(0.5)", "outputs": {"n": "COUNT()"}}]});
    let secs = json!({"lists": [{"name": "H"}], "H": [{
        "where": "POSDIFF($now, ts) <= 1800.0", "outputs": {"n": "COUNT()"}}]});
    same(&half, &secs);
    let bad = json!({"lists": [{"name": "H"}], "H": [{
        "where": "POSDIFF($now, ts) <= YEARS(1)", "outputs": {"n": "COUNT()"}}]});
    assert!(lower(&bad).unwrap_err().contains("no function YEARS"));
}
