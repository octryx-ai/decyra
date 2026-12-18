//! One evaluation: fuzzify the inputs once, fire the rules over index
//! arrays, aggregate and defuzzify each base's outputs. The working arrays
//! live per thread and are reused, so a warm evaluation allocates nothing.

use std::cell::RefCell;

use super::compile::STACK;
use super::config::{And, Combine, Or, Weighting};
use super::defuzz::{aggregate, aggregated, crisp, rounded, scaled};
use super::plan::{Base, CRule, InVar, Instr, NOT, Plan, Source};

#[derive(Default)]
struct Scratch {
    degrees: Vec<f64>,
    acts: Vec<f64>,
    /// The activations of the running base, before they combine.
    local: Vec<f64>,
    pairs: Vec<(u32, f64)>,
    mu: Vec<f64>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::default();
}

pub fn and(how: And, a: f64, b: f64) -> f64 {
    match how {
        And::Min => a.min(b),
        And::Product => a * b,
        And::Bounded => (a + b - 1.0).max(0.0),
    }
}

pub fn or(how: Or, a: f64, b: f64) -> f64 {
    match how {
        Or::Max => a.max(b),
        Or::ProbabilisticSum => a + b - a * b,
        Or::Bounded => (a + b).min(1.0),
    }
}

impl Plan {
    /// The outputs for the field values `values` (in the order of
    /// `fields`; NaN is missing; a category as its index) into `out`
    /// (`width()` slots, in declared order: one per crisp output, one per
    /// term of a `degrees` output). A crisp output nothing fired for is its
    /// default, or NaN without one; a term degree is then 0.
    pub fn evaluate(&self, values: &[f64], out: &mut [f64]) {
        SCRATCH.with_borrow_mut(|s| self.run(values, out, s, None, None));
    }

    /// An evaluation with what happened inside: the strength of every rule
    /// (in the plan's order) and the degree of every input term as the rules
    /// saw it. For `trace`; the outputs are those `evaluate` gives.
    pub(super) fn traced(&self, values: &[f64]) -> (Vec<f64>, Vec<f64>) {
        let mut strengths = vec![0.0; self.rules.len()];
        let mut out = vec![f64::NAN; self.width];
        SCRATCH.with_borrow_mut(|s| {
            self.run(values, &mut out, s, None, Some(&mut strengths));
            (strengths, s.degrees.clone())
        })
    }

    /// The same, and the `n` strongest fired rules as `base#ordinal` with
    /// their degree (after the weight), strongest first.
    pub fn evaluate_fired(&self, values: &[f64], out: &mut [f64], n: usize) -> Vec<(String, f64)> {
        let mut fired = Vec::new();
        SCRATCH.with_borrow_mut(|s| self.run(values, out, s, Some(&mut fired), None));
        fired.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        fired.truncate(n);
        (fired.into_iter())
            .map(|(r, a)| (self.label(r), a))
            .collect()
    }

    fn label(&self, rule: usize) -> String {
        let base = self.bases.iter().find(|b| b.rules.contains(&rule));
        base.map_or_else(String::new, |b| {
            format!("{}#{}", b.name, rule - b.rules.start)
        })
    }

    fn run(
        &self,
        values: &[f64],
        out: &mut [f64],
        s: &mut Scratch,
        mut fired: Option<&mut Vec<(usize, f64)>>,
        mut strengths: Option<&mut Vec<f64>>,
    ) {
        for v in [&mut s.degrees, &mut s.acts, &mut s.local] {
            v.clear();
        }
        s.degrees.resize(self.degrees, 0.0);
        s.acts.resize(self.acts, 0.0);
        s.local.resize(self.acts, 0.0);
        for var in self.inputs.iter().filter(|v| !v.used.is_empty()) {
            if let Source::Field(f) = var.source {
                fuzzify(
                    var,
                    values.get(f).copied().unwrap_or(f64::NAN),
                    &mut s.degrees,
                );
            }
        }
        // An output no rule base sets is what nothing fired gives: its
        // default, or degree 0.
        for o in (0..self.outputs.len()).filter(|&o| self.outputs[o].setters.is_empty()) {
            self.finish(o, out, s);
        }
        for base in &self.bases {
            self.chained(base, out, s);
            for &o in &base.outputs {
                let var = &self.outputs[o];
                s.local[var.offset..var.offset + var.terms.len()].fill(0.0);
            }
            s.pairs.clear();
            self.fire(base, s, fired.as_deref_mut(), strengths.as_deref_mut());
            for &o in &base.outputs {
                let var = &self.outputs[o];
                let terms = var.offset..var.offset + var.terms.len();
                for (a, &l) in s.acts[terms.clone()].iter_mut().zip(&s.local[terms]) {
                    *a = match var.combine {
                        Combine::Max => a.max(l),
                        Combine::SumClamped => (*a + l).min(1.0),
                    };
                }
            }
            for &o in &base.finish {
                self.finish(o, out, s);
            }
        }
    }

    /// Fuzzifies the inputs fed by outputs that `base` reads first.
    fn chained(&self, base: &Base, out: &[f64], s: &mut Scratch) {
        for &v in &base.fuzzify {
            let var = &self.inputs[v];
            match var.source {
                Source::Output(o) => fuzzify(var, out[self.outputs[o].slot], &mut s.degrees),
                Source::Degrees(o) => {
                    let from = self.outputs[o].offset;
                    for &t in &var.used {
                        s.degrees[var.offset + t] = s.acts[from + t].clamp(0.0, 1.0);
                    }
                }
                Source::Field(_) => {}
            }
        }
    }

    /// The value(s) of output `o` once its last setter has run.
    fn finish(&self, o: usize, out: &mut [f64], s: &mut Scratch) {
        let var = &self.outputs[o];
        let acts = &s.acts[var.offset..var.offset + var.terms.len()];
        if var.method.is_degrees() {
            for (slot, &a) in out[var.slot..var.slot + acts.len()].iter_mut().zip(acts) {
                *slot = scaled(var, a);
            }
            return;
        }
        s.mu.resize(var.xs.len(), 0.0);
        let mu = &mut s.mu[..var.xs.len()];
        aggregated(var, acts, &s.pairs, mu);
        out[var.slot] = super::defuzz::stored(var, crisp(var, acts, mu));
    }

    fn fire(
        &self,
        base: &Base,
        s: &mut Scratch,
        mut fired: Option<&mut Vec<(usize, f64)>>,
        mut strengths: Option<&mut Vec<f64>>,
    ) {
        for (i, rule) in self.rules[base.rules.clone()].iter().enumerate() {
            let strength = self.strength(base, rule, &s.degrees);
            if let Some(all) = strengths.as_deref_mut() {
                all[base.rules.start + i] = strength;
            }
            if strength <= 0.0 {
                continue;
            }
            let then = rule.then.start as usize..rule.then.end as usize;
            let mut strongest = 0.0_f64;
            for (&t, &w) in self.thens[then.clone()].iter().zip(&self.weights[then]) {
                let a = match base.weighting {
                    Weighting::Product => strength * w,
                    Weighting::Min => strength.min(w),
                };
                if a <= 0.0 {
                    continue;
                }
                strongest = strongest.max(a);
                let act = &mut s.local[t as usize];
                *act = aggregate(base.aggregation, *act, a);
                if base.pairs {
                    s.pairs.push((t, a));
                }
            }
            if let Some(fired) = fired.as_deref_mut().filter(|_| strongest > 0.0) {
                fired.push((base.rules.start + i, strongest));
            }
        }
    }

    /// The firing strength of a rule's condition.
    fn strength(&self, base: &Base, rule: &CRule, degrees: &[f64]) -> f64 {
        let body = rule.body.start as usize..rule.body.end as usize;
        if rule.conj {
            let mut a = 1.0;
            for &lit in &self.lits[body] {
                a = and(base.and, a, literal(lit, degrees));
                // 0 absorbs every t-norm: the rest cannot raise it.
                if a <= 0.0 {
                    return 0.0;
                }
            }
            return a;
        }
        let mut stack = [0.0_f64; STACK];
        let mut top = 0;
        for instr in &self.code[body] {
            match *instr {
                Instr::Lit(lit) => {
                    stack[top] = literal(lit, degrees);
                    top += 1;
                }
                Instr::Not => stack[top - 1] = 1.0 - stack[top - 1],
                Instr::And | Instr::Or => {
                    top -= 1;
                    let (a, b) = (stack[top - 1], stack[top]);
                    stack[top - 1] = match *instr {
                        Instr::And => and(base.and, a, b),
                        _ => or(base.or, a, b),
                    };
                }
            }
        }
        stack[0]
    }
}

fn literal(lit: u32, degrees: &[f64]) -> f64 {
    let d = degrees[(lit & !NOT) as usize];
    if lit & NOT == 0 { d } else { 1.0 - d }
}

/// The degree of every used term of `var` for `x`; all 0 when `x` is
/// missing (NaN) or, without clamping, outside the range. With `quantize`
/// the value is first mapped onto the codes.
fn fuzzify(var: &InVar, x: f64, degrees: &mut [f64]) {
    let terms = &mut degrees[var.offset..var.offset + var.shapes.len()];
    if x.is_nan() {
        terms.fill(0.0);
        return;
    }
    let mut x = x;
    if let Some((lo, hi)) = var.range {
        if !(lo..=hi).contains(&x) {
            if !var.clamp {
                terms.fill(0.0);
                return;
            }
            x = x.clamp(lo, hi);
        }
        if let Some((c0, c1, how)) = var.quantize {
            x = rounded(how, c0 + (x - lo) / (hi - lo) * (c1 - c0));
        }
    }
    for &t in &var.used {
        let d = var.shapes[t].degree(x, terms);
        terms[t] = d;
    }
}
