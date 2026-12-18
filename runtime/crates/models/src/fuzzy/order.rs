//! The rule bases in evaluation order — every setter of an output before
//! any base that reads it, else declared order — and their rules placed
//! in the plan's flat arrays.

use std::collections::BTreeSet;

use super::compile::{Draft, Pending};
use super::config::RuleBase;
use super::plan::{Base, CRule, Plan, Source};

/// The bases in evaluation order: declared order where nothing forces
/// another, a base reading an output after every base that sets it.
pub(super) fn order(
    plan: &Plan,
    bases: &[RuleBase],
    drafts: &[Draft],
) -> Result<Vec<usize>, String> {
    let after = |b: usize| -> BTreeSet<usize> {
        (drafts[b].reads.iter())
            .flat_map(|&v| match plan.inputs[v].source {
                Source::Output(o) | Source::Degrees(o) => plan.outputs[o].setters.as_slice(),
                Source::Field(_) => &[],
            })
            .copied()
            .collect()
    };
    let needs: Vec<BTreeSet<usize>> = (0..drafts.len()).map(after).collect();
    let mut done: Vec<usize> = Vec::with_capacity(drafts.len());
    while done.len() < drafts.len() {
        let next = (0..drafts.len())
            .find(|b| !done.contains(b) && needs[*b].iter().all(|n| done.contains(n)));
        let Some(next) = next else {
            let left: Vec<&str> = (0..drafts.len())
                .filter(|b| !done.contains(b))
                .map(|b| bases[b].name.as_str())
                .collect();
            return Err(format!(
                "rule bases read each other's outputs in a cycle: {left:?}"
            ));
        };
        done.push(next);
    }
    Ok(done)
}

pub(super) fn place(plan: &mut Plan, bases: &[RuleBase], mut drafts: Vec<Draft>, order: &[usize]) {
    let mut fuzzified = BTreeSet::new();
    let last = last_setters(plan, order);
    for (at, &b) in order.iter().enumerate() {
        let d = std::mem::replace(
            &mut drafts[b],
            Draft {
                rules: Vec::new(),
                outputs: BTreeSet::new(),
                reads: BTreeSet::new(),
            },
        );
        let fuzzify = (d.reads.iter().copied())
            .filter(|&v| !matches!(plan.inputs[v].source, Source::Field(_)))
            .filter(|&v| fuzzified.insert(v))
            .collect();
        let start = plan.rules.len();
        for r in d.rules {
            push(plan, r);
        }
        plan.bases.push(Base {
            name: bases[b].name.clone(),
            declared: b,
            and: bases[b].and,
            or: bases[b].or,
            aggregation: bases[b].aggregation,
            weighting: bases[b].weighting,
            rules: start..plan.rules.len(),
            fuzzify,
            finish: (d.outputs.iter().copied())
                .filter(|&o| last[o] == at)
                .collect(),
            pairs: (d.outputs.iter()).any(|&o| super::defuzz::per_rule(&plan.outputs[o])),
            outputs: d.outputs.into_iter().collect(),
        });
    }
}

/// The position in `order` of each output's last setter.
fn last_setters(plan: &Plan, order: &[usize]) -> Vec<usize> {
    let at = |b: &usize| order.iter().position(|o| o == b).unwrap_or(0);
    (plan.outputs.iter())
        .map(|o| o.setters.iter().map(at).max().unwrap_or(0))
        .collect()
}

#[allow(clippy::cast_possible_truncation)]
fn push(plan: &mut Plan, r: Pending) {
    let span = |from: usize, to: usize| from as u32..to as u32;
    let then_start = plan.thens.len();
    for (t, w) in r.thens {
        plan.thens.push(t);
        plan.weights.push(w.unwrap_or(1.0));
    }
    let then = span(then_start, plan.thens.len());
    let (conj, body) = if let Some(lits) = r.conj {
        let start = plan.lits.len();
        plan.lits.extend(lits);
        (true, span(start, plan.lits.len()))
    } else {
        let start = plan.code.len();
        plan.code.extend(r.code);
        (false, span(start, plan.code.len()))
    };
    plan.rules.push(CRule { conj, body, then });
}
