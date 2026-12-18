//! Rules as rows: one cell per input column (`*` or `""` any, `!t` IS NOT
//! t, a list of such terms: all of them), then one term per output (a list:
//! several terms, each a term or `[term, weight]`) and no weight, one for
//! all, or one per output. For large rule bases this is the compact form.

use serde::Deserialize;

use super::compile::{Draft, Pending, input, output};
use super::config::{RuleData, RuleTable};
use super::plan::Plan;

/// The output (or outputs) a rule table sets.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Then {
    One(String),
    Many(Vec<String>),
}

impl Then {
    pub fn names(&self) -> &[String] {
        match self {
            Self::One(name) => std::slice::from_ref(name),
            Self::Many(names) => names,
        }
    }
}

pub(super) fn rules(plan: &Plan, table: &RuleTable, d: &mut Draft) -> Result<(), String> {
    let (width, outs) = (table.columns.len(), table.then.names());
    let n = outs.len();
    if n == 0 {
        return Err("`then` names no output".into());
    }
    for (r, row) in table.rows.iter().enumerate() {
        let at = |e: String| format!("row {r}: {e}");
        let shapes = [width + n, width + n + 1, width + 2 * n];
        if !shapes.contains(&row.len()) {
            return Err(at(format!(
                "expected {} cells (terms, then weights: none, one, or one per output)",
                width + n
            )));
        }
        let mut lits = Vec::with_capacity(width);
        for (var, cell) in table.columns.iter().zip(row) {
            for term in cell_terms(cell).map_err(at)? {
                if !matches!(term, "*" | "") {
                    let (not, term) = term.strip_prefix('!').map_or((false, term), |t| (true, t));
                    lits.push(input(plan, var, term, not, d).map_err(at)?);
                }
            }
        }
        let thens = consequents(plan, outs, &row[width..], d).map_err(at)?;
        d.rules.push(Pending {
            conj: Some(lits),
            code: Vec::new(),
            thens,
        });
    }
    Ok(())
}

/// A rule given as data: its conditions as one conjunction, its consequents
/// with their own weight or the rule's `with`.
pub(super) fn data_rule(plan: &Plan, r: &RuleData, d: &mut Draft) -> Result<Pending, String> {
    let mut lits = Vec::with_capacity(r.when.len());
    for (var, cell) in &r.when {
        for term in cell_terms(cell)? {
            let (not, term) = term.strip_prefix('!').map_or((false, term), |t| (true, t));
            lits.push(input(plan, var, term, not, d)?);
        }
    }
    let with = (r.with.map(|w| weight_of(&serde_json::json!(w)))).transpose()?;
    let mut thens = Vec::with_capacity(r.then.len());
    for (out, cell) in &r.then {
        for (term, own) in output_terms(cell)? {
            thens.push((output(plan, out, term, d)?, own.or(with)));
        }
    }
    if thens.is_empty() {
        return Err("`then` sets no output".into());
    }
    Ok(Pending {
        conj: Some(lits),
        code: Vec::new(),
        thens,
    })
}

/// A row's consequents: one term per output (`*` or `""`: none), then no
/// weight, one for all, or one per output.
fn consequents(
    plan: &Plan,
    outs: &[String],
    cells: &[serde_json::Value],
    d: &mut Draft,
) -> Result<Vec<(u32, Option<f64>)>, String> {
    let weights = &cells[outs.len()..];
    let mut thens = Vec::with_capacity(outs.len());
    for (k, out) in outs.iter().enumerate() {
        let weight = match weights.get(if weights.len() == 1 { 0 } else { k }) {
            None => None,
            Some(w) => Some(weight_of(w)?),
        };
        for (term, own) in output_terms(&cells[k])? {
            if matches!(term, "*" | "") {
                continue;
            }
            thens.push((output(plan, out, term, d)?, own.or(weight)));
        }
    }
    Ok(thens)
}

pub(super) fn weight_of(w: &serde_json::Value) -> Result<f64, String> {
    (w.as_f64().filter(|w| w.is_finite() && *w >= 0.0))
        .ok_or_else(|| "a weight is not a number ≥ 0".into())
}

/// The terms of a condition cell: a text, or a list of texts (all hold).
pub(super) fn cell_terms(cell: &serde_json::Value) -> Result<Vec<&str>, String> {
    match cell {
        serde_json::Value::Array(items) if !items.is_empty() => items.iter().map(term).collect(),
        other => Ok(vec![term(other)?]),
    }
}

fn term(v: &serde_json::Value) -> Result<&str, String> {
    v.as_str().ok_or_else(|| format!("'{v}' is not a term"))
}

/// The terms of an output cell with their own weights: a text, or a list of
/// texts and `[term, weight]` pairs (one consequent each).
pub(super) fn output_terms(cell: &serde_json::Value) -> Result<Vec<(&str, Option<f64>)>, String> {
    match cell {
        serde_json::Value::Array(items) if !items.is_empty() && !is_pair(cell) => {
            items.iter().map(output_term).collect()
        }
        other => Ok(vec![output_term(other)?]),
    }
}

/// `[term, weight]`.
fn is_pair(v: &serde_json::Value) -> bool {
    v.as_array()
        .is_some_and(|p| p.len() == 2 && p[0].is_string() && p[1].is_number())
}

fn output_term(v: &serde_json::Value) -> Result<(&str, Option<f64>), String> {
    match v {
        serde_json::Value::String(t) => Ok((t.as_str(), None)),
        serde_json::Value::Array(pair) if is_pair(v) => {
            Ok((term(&pair[0])?, Some(weight_of(&pair[1])?)))
        }
        _ => Err("an output term is a text, a list of them, or [term, weight]".into()),
    }
}
