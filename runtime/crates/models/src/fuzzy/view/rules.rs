//! The rules of a rule base as a reader sees them: each rule's conditions
//! (input, term, whether "not") and what it gives (result, term, weight),
//! with where it is written (a rule of `rules`, or a row of a table).

use serde_json::{Value, json};

use super::super::config::{RuleBase, RuleData, RuleDef, RuleTable};
use super::super::rule::{self, Cond};
use super::super::table::{cell_terms, output_terms, weight_of};
use super::key;

/// One rule base with its rules in the order a run takes them.
pub(super) fn base(b: &RuleBase) -> Result<Value, String> {
    let at = |e: String| format!("rule base '{}': {e}", b.name);
    let mut rules = Vec::new();
    for (n, def) in b.rules.iter().enumerate() {
        let mut one = match def {
            RuleDef::Text(text) => text_rule(text, b.weight_scale),
            RuleDef::Data(data) => data_rule(data, b.weight_scale),
        }
        .map_err(|e| at(format!("rule {n}: {e}")))?;
        one["source"] = json!({"rule": n});
        rules.push(one);
    }
    for (t, table) in b.tables.iter().enumerate() {
        for (r, row) in table.rows.iter().enumerate() {
            let mut one = table_rule(table, row, b.weight_scale)
                .map_err(|e| at(format!("table {t}, row {r}: {e}")))?;
            one["source"] = json!({"table": t, "row": r});
            rules.push(one);
        }
    }
    Ok(json!({
        "name": b.name, "and": key(b.and), "or": key(b.or), "implication": key(b.implication),
        "aggregation": key(b.aggregation), "weighting": key(b.weighting),
        "weightScale": b.weight_scale, "rules": rules,
    }))
}

/// A condition `input IS [NOT] term`.
fn is(input: &str, term: &str, not: bool) -> Value {
    json!({"input": input, "term": term, "not": not})
}

/// A condition cell's terms (`!t`: not t; `*` or empty: any value).
fn cell(input: &str, value: &Value, out: &mut Vec<Value>) -> Result<(), String> {
    for term in cell_terms(value)? {
        if !matches!(term, "*" | "") {
            let (not, term) = term.strip_prefix('!').map_or((false, term), |t| (true, t));
            out.push(is(input, term, not));
        }
    }
    Ok(())
}

/// What a rule gives: the result, its term, the weight as written (none: the
/// full weight) and the share of the rule's degree it stands for.
fn gives(output: &str, term: &str, weight: Option<f64>, scale: f64) -> Value {
    json!({"output": output, "term": term, "weight": weight, "share": weight.map_or(1.0, |w| w / scale)})
}

fn data_rule(r: &RuleData, scale: f64) -> Result<Value, String> {
    let mut when = Vec::new();
    for (input, value) in &r.when {
        cell(input, value, &mut when)?;
    }
    let mut then = Vec::new();
    for (output, value) in &r.then {
        for (term, own) in output_terms(value)? {
            then.push(gives(output, term, own.or(r.with), scale));
        }
    }
    Ok(json!({"when": when, "then": then}))
}

fn table_rule(table: &RuleTable, row: &[Value], scale: f64) -> Result<Value, String> {
    let (width, outs) = (table.columns.len(), table.then.names());
    if row.len() < width + outs.len() {
        return Err(format!("expected at least {} cells", width + outs.len()));
    }
    let mut when = Vec::new();
    for (input, value) in table.columns.iter().zip(row) {
        cell(input, value, &mut when)?;
    }
    let weights = &row[width + outs.len()..];
    let mut then = Vec::new();
    for (k, output) in outs.iter().enumerate() {
        let weight = weights.get(if weights.len() == 1 { 0 } else { k });
        let weight = weight.map(weight_of).transpose()?;
        for (term, own) in output_terms(&row[width + k])? {
            if !matches!(term, "*" | "") {
                then.push(gives(output, term, own.or(weight), scale));
            }
        }
    }
    Ok(json!({"when": when, "then": then}))
}

/// A rule written as text: its conditions as a list when they all must hold,
/// else the whole condition as a tree (`all` / `any` / `not`).
fn text_rule(text: &str, scale: f64) -> Result<Value, String> {
    let parsed = rule::parse(text)?;
    let then: Vec<Value> = (parsed.then.iter())
        .map(|(output, term, weight)| gives(output, term, *weight, scale))
        .collect();
    let mut when = Vec::new();
    let mut one = json!({"text": text, "then": then});
    if all_of(&parsed.cond, &mut when) {
        one["when"] = json!(when);
    } else {
        one["condition"] = tree(&parsed.cond);
    }
    Ok(one)
}

/// Collects a condition that is only `IS` joined by `AND`; false for any other.
fn all_of(cond: &Cond, out: &mut Vec<Value>) -> bool {
    match cond {
        Cond::Is { var, term, not } => {
            out.push(is(var, term, *not));
            true
        }
        Cond::And(a, b) => all_of(a, out) && all_of(b, out),
        Cond::Or(..) | Cond::Not(_) => false,
    }
}

fn tree(cond: &Cond) -> Value {
    match cond {
        Cond::Is { var, term, not } => is(var, term, *not),
        Cond::And(a, b) => json!({"all": [tree(a), tree(b)]}),
        Cond::Or(a, b) => json!({"any": [tree(a), tree(b)]}),
        Cond::Not(a) => json!({"not": tree(a)}),
    }
}
