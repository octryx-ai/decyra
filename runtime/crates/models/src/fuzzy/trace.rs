//! One evaluation told as a reader asks about it: how far every input term
//! held, how far every rule's condition held, what each rule gave and, for
//! a rule that did not hold fully, the condition that held least. The
//! numbers are those of the evaluation itself (`Plan::traced`).

use serde_json::{Value, json};

use super::config::Weighting;
use super::plan::{CRule, NOT, Plan};

impl Plan {
    /// The trace of the evaluation for the field values `values` (as
    /// `evaluate` takes them): `{terms: [{input, term, degree}], rules:
    /// [{index, base, degree, result, gives, weakest?}]}`. A rule's `index`
    /// counts through the rule bases as declared; `degree` is how far its
    /// condition held, `result` the highest degree it gave a result term.
    pub fn trace(&self, values: &[f64]) -> Value {
        let (strengths, degrees) = self.traced(values);
        let terms: Vec<Value> = (self.inputs.iter())
            .flat_map(|var| var.used.iter().map(move |&t| (var, t)))
            .map(|(var, t)| {
                json!({"input": var.name, "term": var.terms[t],
                       "degree": round(degrees[var.offset + t])})
            })
            .collect();
        // Where each base's rules start when the bases are counted as declared.
        let mut sizes = vec![0; self.bases.len()];
        for base in &self.bases {
            sizes[base.declared] = base.rules.len();
        }
        let mut rules = Vec::with_capacity(self.rules.len());
        for base in &self.bases {
            let first: usize = sizes[..base.declared].iter().sum();
            for (i, rule) in self.rules[base.rules.clone()].iter().enumerate() {
                let strength = strengths[base.rules.start + i];
                let gives = self.gives(rule, strength, base.weighting);
                let result = (gives.iter())
                    .filter_map(|g| g["degree"].as_f64())
                    .fold(0.0, f64::max);
                let mut one = json!({"index": first + i, "base": base.name,
                    "degree": round(strength), "result": result, "gives": gives});
                if let Some(weakest) = self.weakest(rule, strength, &degrees) {
                    one["weakest"] = weakest;
                }
                rules.push((first + i, one));
            }
        }
        rules.sort_by_key(|(index, _)| *index);
        let rules: Vec<Value> = rules.into_iter().map(|(_, rule)| rule).collect();
        json!({"terms": terms, "rules": rules})
    }

    /// What a rule gave each of its result terms at this strength.
    fn gives(&self, rule: &CRule, strength: f64, weighting: Weighting) -> Vec<Value> {
        let then = rule.then.start as usize..rule.then.end as usize;
        (self.thens[then.clone()].iter().zip(&self.weights[then]))
            .map(|(&t, &weight)| {
                let degree = match weighting {
                    Weighting::Product => strength * weight,
                    Weighting::Min => strength.min(weight),
                };
                let found = (self.outputs.iter())
                    .find(|o| (o.offset..o.offset + o.terms.len()).contains(&(t as usize)));
                let (output, term) = found.map_or(("", ""), |o| {
                    (o.name.as_str(), o.terms[t as usize - o.offset].as_str())
                });
                json!({"output": output, "term": term, "degree": round(degree.max(0.0))})
            })
            .collect()
    }

    /// The condition that held least, for a rule whose conditions must all
    /// hold and that did not hold fully.
    fn weakest(&self, rule: &CRule, strength: f64, degrees: &[f64]) -> Option<Value> {
        if !rule.conj || strength >= 1.0 {
            return None;
        }
        let body = rule.body.start as usize..rule.body.end as usize;
        let held = |lit: u32| {
            let d = degrees[(lit & !NOT) as usize];
            if lit & NOT == 0 { d } else { 1.0 - d }
        };
        let lit = (self.lits[body].iter().copied()).min_by(|a, b| held(*a).total_cmp(&held(*b)))?;
        let at = (lit & !NOT) as usize;
        let var =
            (self.inputs.iter()).find(|v| (v.offset..v.offset + v.terms.len()).contains(&at))?;
        Some(
            json!({"input": var.name, "term": var.terms[at - var.offset],
                    "not": lit & NOT != 0, "degree": round(held(lit))}),
        )
    }
}

/// A degree to six places.
fn round(degree: f64) -> f64 {
    (degree * 1e6).round() / 1e6
}
