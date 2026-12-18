//! Rule bases to flat rules: names to indices, conjunctions to literal
//! lists, other conditions to postfix code, weights to [0, 1]; `order.rs`
//! then orders the bases and places their rules.

use std::collections::BTreeSet;

use super::config::RuleBase;
use super::plan::{Instr, NOT, Plan};
use super::rule::{self, Cond};

/// The deepest stack a condition may need.
pub const STACK: usize = 32;

/// A rule before it is placed in the plan.
pub(super) struct Pending {
    pub conj: Option<Vec<u32>>,
    pub code: Vec<Instr>,
    /// Activation indices with their weight as written (`None`: full).
    pub thens: Vec<(u32, Option<f64>)>,
}

/// A rule base before ordering: its rules, outputs and inputs read.
pub(super) struct Draft {
    pub rules: Vec<Pending>,
    pub outputs: BTreeSet<usize>,
    pub reads: BTreeSet<usize>,
}

pub fn rule_bases(plan: &mut Plan, bases: &[RuleBase]) -> Result<(), String> {
    let mut drafts = Vec::with_capacity(bases.len());
    for (b, base) in bases.iter().enumerate() {
        if bases[..b].iter().any(|o| o.name == base.name) {
            return Err(format!("rule base '{}' twice", base.name));
        }
        let draft = draft(plan, base).map_err(|e| format!("rule base '{}': {e}", base.name))?;
        claim(plan, base, b, &draft)?;
        drafts.push(draft);
    }
    let order = super::order::order(plan, bases, &drafts)?;
    super::order::place(plan, bases, drafts, &order);
    Ok(())
}

fn draft(plan: &Plan, base: &RuleBase) -> Result<Draft, String> {
    let mut d = Draft {
        rules: Vec::new(),
        outputs: BTreeSet::new(),
        reads: BTreeSet::new(),
    };
    for (n, def) in base.rules.iter().enumerate() {
        let pending = match def {
            super::config::RuleDef::Text(text) => {
                rule::parse(text).and_then(|parsed| text_rule(plan, &parsed, &mut d))
            }
            super::config::RuleDef::Data(data) => super::table::data_rule(plan, data, &mut d),
        };
        d.rules.push(pending.map_err(|e| format!("rule {n}: {e}"))?);
    }
    for (n, table) in base.tables.iter().enumerate() {
        super::table::rules(plan, table, &mut d).map_err(|e| format!("table {n}: {e}"))?;
    }
    if !(base.weight_scale.is_finite() && base.weight_scale > 0.0) {
        return Err("`weightScale` must be a positive number".into());
    }
    for (n, r) in d.rules.iter_mut().enumerate() {
        for (_, weight) in &mut r.thens {
            *weight = weight.map(|w| w / base.weight_scale);
            if weight.is_some_and(|w| w > 1.0) {
                return Err(format!("rule {n}: weight above `weightScale`"));
            }
        }
    }
    Ok(d)
}

/// The base claims its outputs; only a `degrees` output may have several
/// setters (combined by its `combine`).
fn claim(plan: &mut Plan, base: &RuleBase, b: usize, d: &Draft) -> Result<(), String> {
    for &o in &d.outputs {
        let out = &mut plan.outputs[o];
        if !out.setters.is_empty() && !out.method.is_degrees() {
            return Err(format!("output '{}' is set by two rule bases", out.name));
        }
        out.setters.push(b);
        out.implication = base.implication;
        out.aggregation = base.aggregation;
    }
    Ok(())
}

pub(super) fn input(
    plan: &Plan,
    var: &str,
    term: &str,
    not: bool,
    d: &mut Draft,
) -> Result<u32, String> {
    let v = (plan.inputs.iter().position(|i| i.name == var))
        .ok_or_else(|| format!("no input variable '{var}'"))?;
    let i = &plan.inputs[v];
    let t = (i.terms.iter().position(|t| t == term))
        .ok_or_else(|| format!("input '{var}' has no term '{term}'"))?;
    d.reads.insert(v);
    let index = u32::try_from(i.offset + t).map_err(|_| "too many terms")?;
    Ok(if not { index | NOT } else { index })
}

pub(super) fn output(plan: &Plan, var: &str, term: &str, d: &mut Draft) -> Result<u32, String> {
    let o = (plan.outputs.iter().position(|o| o.name == var))
        .ok_or_else(|| format!("no output variable '{var}'"))?;
    let out = &plan.outputs[o];
    let t = (out.terms.iter().position(|t| t == term))
        .ok_or_else(|| format!("output '{var}' has no term '{term}'"))?;
    d.outputs.insert(o);
    u32::try_from(out.offset + t).map_err(|_| "too many terms".into())
}

fn text_rule(plan: &Plan, r: &rule::Rule, d: &mut Draft) -> Result<Pending, String> {
    let thens = (r.then.iter())
        .map(|(var, term, weight)| Ok((output(plan, var, term, d)?, *weight)))
        .collect::<Result<_, String>>()?;
    let mut leaves = Vec::new();
    let conj = if conjunction(&r.cond, &mut leaves) {
        let lits = (leaves.iter())
            .map(|(var, term, not)| input(plan, var, term, *not, d))
            .collect::<Result<_, _>>()?;
        Some(lits)
    } else {
        None
    };
    let mut code = Vec::new();
    if conj.is_none() {
        let depth = postfix(plan, &r.cond, &mut code, d)?;
        if depth > STACK {
            return Err(format!("condition nests deeper than {STACK}"));
        }
    }
    Ok(Pending { conj, code, thens })
}

/// True when `cond` is only `IS` leaves joined by `AND`; collects them.
fn conjunction<'c>(cond: &'c Cond, out: &mut Vec<(&'c str, &'c str, bool)>) -> bool {
    match cond {
        Cond::Is { var, term, not } => {
            out.push((var, term, *not));
            true
        }
        Cond::And(a, b) => conjunction(a, out) && conjunction(b, out),
        Cond::Or(..) | Cond::Not(_) => false,
    }
}

/// Emits postfix code; returns the stack depth it needs.
fn postfix(
    plan: &Plan,
    cond: &Cond,
    code: &mut Vec<Instr>,
    d: &mut Draft,
) -> Result<usize, String> {
    Ok(match cond {
        Cond::Is { var, term, not } => {
            code.push(Instr::Lit(input(plan, var, term, *not, d)?));
            1
        }
        Cond::Not(inner) => {
            let depth = postfix(plan, inner, code, d)?;
            code.push(Instr::Not);
            depth
        }
        Cond::And(a, b) | Cond::Or(a, b) => {
            let left = postfix(plan, a, code, d)?;
            let right = postfix(plan, b, code, d)?;
            code.push(if matches!(cond, Cond::And(..)) {
                Instr::And
            } else {
                Instr::Or
            });
            left.max(right + 1)
        }
    })
}
