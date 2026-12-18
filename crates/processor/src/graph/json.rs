//! The graph as JSON (`decyra graph --format json`, the admin route) and
//! the focus on one resource, step or field.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{Graph, Timings};

fn round(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

fn count(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

impl Graph {
    fn name(&self, i: usize) -> String {
        self.resources[i].name.clone()
    }

    fn ms(&self, i: usize, timings: Option<&Timings>) -> Option<f64> {
        timings.map(|t| self.resources[i].steps.iter().map(|s| t.ms(s)).sum())
    }

    /// The whole graph as JSON; with `timings`, milliseconds per step and
    /// resource and the critical path in milliseconds.
    pub fn to_json(&self, timings: Option<&Timings>) -> Value {
        let lanes = self.lanes();
        let before = self.ordered();
        let resources: Vec<Value> = (0..self.resources.len())
            .map(|i| self.resource(i, &lanes, &before, timings))
            .collect();
        let name = |i: usize| self.name(i);
        let edges: Vec<Value> = (self.edges.iter())
            .map(|((a, b), e)| json!({"from": name(*a), "to": name(*b), "fields": e.fields, "possible": e.possible}))
            .collect();
        let conflicts: Vec<Value> = (self.conflicts.iter())
            .map(|(f, by)| json!({"field": f, "resources": by.iter().map(|&i| name(i)).collect::<Vec<_>>()}))
            .collect();
        let unknown: Vec<Value> = (self.unknown.iter())
            .map(|(s, r, why)| json!({"step": s, "resource": name(*r), "why": why}))
            .collect();
        let lane_count = lanes.iter().max().map_or(0, |m| m + 1);
        let by_lane: Vec<Vec<String>> = (0..lane_count)
            .map(|l| {
                (0..lanes.len())
                    .filter(|&i| lanes[i] == l && !self.resources[i].view)
                    .map(name)
                    .collect()
            })
            .collect();
        json!({"pipeline": self.pipeline, "resources": resources, "edges": edges, "conflicts": conflicts,
            "unknown": unknown, "lanes": by_lane, "criticalPath": self.critical_json(timings), "steps": self.steps_json(timings)})
    }

    fn resource(
        &self,
        i: usize,
        lanes: &[usize],
        before: &[BTreeSet<usize>],
        timings: Option<&Timings>,
    ) -> Value {
        let r = &self.resources[i];
        let reads: Vec<Value> = (self.edges.iter().filter(|((_, to), _)| *to == i))
            .map(|((from, _), e)| json!({"resource": self.name(*from), "fields": e.fields, "possible": e.possible}))
            .collect();
        let with: Vec<String> = (0..self.resources.len())
            .filter(|&j| !r.view && !self.resources[j].view && j != i)
            .filter(|&j| !before[i].contains(&j) && !before[j].contains(&i))
            .map(|j| self.name(j))
            .collect();
        let mut out = json!({"name": r.name, "section": r.section, "steps": r.steps.len(),
            "lane": lanes[i], "readsFrom": reads, "input": self.input[i], "canRunWith": with});
        if let Some(ms) = self.ms(i, timings) {
            out["ms"] = json!(round(ms));
        }
        if r.view {
            out["view"] = json!(true);
        }
        out
    }

    fn critical_json(&self, timings: Option<&Timings>) -> Value {
        let weight = |i: usize| {
            self.ms(i, timings)
                .unwrap_or_else(|| count(self.resources[i].steps.len()))
        };
        let (path, total) = self.critical(&weight);
        let mut critical =
            json!({"resources": path.into_iter().map(|i| self.name(i)).collect::<Vec<_>>()});
        if timings.is_some() {
            critical["ms"] = json!(round(total));
            critical["sequentialMs"] = json!(round((0..self.resources.len()).map(weight).sum()));
        } else {
            critical["steps"] = json!(total);
        }
        critical
    }

    fn steps_json(&self, timings: Option<&Timings>) -> Vec<Value> {
        (self.step_reads.iter())
            .map(|(s, block, r, writers)| {
                let reads: Vec<Value> = (writers.iter())
                    .map(|w| json!({"step": w.step, "field": w.field, "possible": w.possible}))
                    .collect();
                let mut out =
                    json!({"name": s, "block": block, "resource": self.name(*r), "reads": reads});
                if let Some(t) = timings {
                    out["ms"] = json!(round(t.ms(s)));
                }
                out
            })
            .collect()
    }

    /// What `name` (a resource, a step or a field) reads from and what
    /// reads it: writers and readers, all resources upstream and downstream.
    pub fn focus(&self, name: &str) -> Option<Value> {
        let names = |set: &BTreeSet<usize>| set.iter().map(|&i| self.name(i)).collect::<Vec<_>>();
        let before = self.ordered();
        let up = |set: &BTreeSet<usize>| {
            names(
                &set.iter()
                    .flat_map(|&i| before[i].iter().copied())
                    .collect(),
            )
        };
        let down = |set: &BTreeSet<usize>| {
            names(
                &(0..before.len())
                    .filter(|j| set.iter().any(|i| before[*j].contains(i)))
                    .collect(),
            )
        };
        let step = (self.step_reads.iter())
            .find(|(s, ..)| s == name)
            .map(|(_, _, r, _)| *r);
        if let Some(r) = self.index(name).or(step) {
            let set = BTreeSet::from([r]);
            let kind = if step.is_some() && self.index(name).is_none() {
                "step"
            } else {
                "resource"
            };
            return Some(
                json!({"focus": name, "kind": kind, "resource": self.name(r),
                "upstream": up(&set), "downstream": down(&set)}),
            );
        }
        let (writers, readers, steps) = self.field_use(name);
        if writers.is_empty() && readers.is_empty() {
            return None;
        }
        Some(
            json!({"focus": name, "kind": "field", "writtenBy": names(&writers), "readBy": names(&readers),
            "readingSteps": steps, "upstream": up(&writers), "downstream": down(&readers)}),
        )
    }

    /// The resources that write `field` and those that read it, and the
    /// steps that read it.
    fn field_use(&self, field: &str) -> (BTreeSet<usize>, BTreeSet<usize>, BTreeSet<String>) {
        let (mut writers, mut readers, mut steps) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for (step, _, r, ws) in &self.step_reads {
            for w in ws.iter().filter(|w| w.field == field) {
                let by = (self.step_reads.iter())
                    .find(|(s, ..)| *s == w.step)
                    .map(|(_, _, r, _)| *r);
                writers.extend(by);
                readers.insert(*r);
                steps.insert(step.clone());
            }
        }
        writers.extend(self.conflicts.get(field).into_iter().flatten().copied());
        (writers, readers, steps)
    }
}
