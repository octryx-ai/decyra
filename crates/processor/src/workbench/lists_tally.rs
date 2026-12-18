//! The figures of `POST /lists-impact` per list and tenant of the check:
//! requests replayed, requests that hit the list before and after the
//! change, and requests whose answer differs while their hits on the list
//! differ (so that with several lists each change counts its own).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::diffpaths::changed_paths;
use super::lists_replay::Checked;
use crate::lists::impact::hits;

#[derive(Default, Clone, Copy)]
struct Figures {
    requests: u64,
    hits_before: u64,
    hits_after: u64,
    decisions_changed: u64,
}

impl Figures {
    fn add(&mut self, before: bool, after: bool, changed: bool) {
        self.requests += 1;
        self.hits_before += u64::from(before);
        self.hits_after += u64::from(after);
        self.decisions_changed += u64::from(changed);
    }

    fn json(self) -> Map<String, Value> {
        let figures = [
            ("requests", self.requests),
            ("hitsBefore", self.hits_before),
            ("hitsAfter", self.hits_after),
            ("decisionsChanged", self.decisions_changed),
        ];
        (figures.into_iter())
            .map(|(name, n)| (name.to_owned(), json!(n)))
            .collect()
    }
}

/// One list with list data.
struct Counted {
    /// The steps that check it.
    steps: Vec<String>,
    datasources: BTreeSet<String>,
    generation: String,
    total: Figures,
    /// By the tenant of the check (`None`: the step names none).
    tenants: BTreeMap<Option<String>, Figures>,
}

pub(super) struct Tally {
    counted: BTreeMap<String, Counted>,
    /// Lists whose source has no list data.
    missing: Vec<String>,
    requests: u64,
    timed_out: bool,
}

impl Tally {
    pub fn new(
        checked: &BTreeMap<String, Checked>,
        generations: &BTreeMap<String, String>,
    ) -> Self {
        let mut counted = BTreeMap::new();
        let mut missing = Vec::new();
        for (list, c) in checked {
            let Some(generation) = generations.get(list) else {
                missing.push(list.clone());
                continue;
            };
            counted.insert(
                list.clone(),
                Counted {
                    steps: c.steps.iter().map(|(s, _)| s.clone()).collect(),
                    datasources: c.steps.iter().map(|(_, d)| d.clone()).collect(),
                    generation: generation.clone(),
                    total: Figures::default(),
                    tenants: BTreeMap::new(),
                },
            );
        }
        Self {
            counted,
            missing,
            requests: 0,
            timed_out: false,
        }
    }

    pub fn timed_out(&mut self) {
        self.timed_out = true;
    }

    /// One request simulated before and after.
    pub fn add(&mut self, before: &Value, after: &Value) {
        self.requests += 1;
        let answer = changed_paths("response", &before["response"], &after["response"], &[]);
        for (list, c) in &mut self.counted {
            let steps: Vec<&str> = c.steps.iter().map(String::as_str).collect();
            let (old, new) = (entries(before, &steps, list), entries(after, &steps, list));
            let changed = !answer.is_empty() && old != new;
            let (hit_before, hit_after) = (!old.is_empty(), !new.is_empty());
            c.total.add(hit_before, hit_after, changed);
            if let Some(node) = ran(before, &steps) {
                let tenant = node["tenant"].as_str().map(str::to_owned);
                let figures = c.tenants.entry(tenant).or_default();
                figures.add(hit_before, hit_after, changed);
            }
        }
    }

    pub fn answer(&self, pipeline: &str, cut: bool) -> Value {
        let mut lists = Map::new();
        for (list, c) in &self.counted {
            let mut figures = c.total.json();
            figures.insert("datasources".into(), json!(c.datasources));
            figures.insert("generation".into(), json!(c.generation));
            let tenants = c.tenants.iter().map(|(tenant, f)| {
                let mut row = f.json();
                row.insert("tenant".into(), json!(tenant));
                Value::Object(row)
            });
            figures.insert("tenants".into(), tenants.collect());
            lists.insert(list.clone(), Value::Object(figures));
        }
        for list in &self.missing {
            lists.insert(list.clone(), json!({"note": "no list data"}));
        }
        let limited_by: Vec<&str> = [("requests", cut), ("time", self.timed_out)]
            .into_iter()
            .filter_map(|(why, hit)| hit.then_some(why))
            .collect();
        let mut answer = json!({"pipeline": pipeline, "requests": self.requests,
            "limited": !limited_by.is_empty(), "lists": lists});
        if !limited_by.is_empty() {
            answer["limitedBy"] = json!(limited_by);
        }
        answer
    }
}

/// The ids of the entries of `list` the steps hit.
fn entries(sim: &Value, steps: &[&str], list: &str) -> BTreeSet<String> {
    let found = hits(sim, steps).into_iter();
    found
        .filter(|(l, _, _)| l == list)
        .map(|(_, _, id)| id)
        .collect()
}

/// The output of the first of `steps` that ran, if one did.
fn ran<'a>(sim: &'a Value, steps: &[&str]) -> Option<&'a Value> {
    steps
        .iter()
        .map(|s| &sim["nodes"][*s])
        .find(|n| n.is_object())
}
