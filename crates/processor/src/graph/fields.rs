//! The steps of a pipeline as the graph sees them, and where a field of a
//! step's value was written: a `map` step passes the fields of the maps it
//! starts from and merges (the order of `decyra_module_scoring`'s map:
//! from → merge → keep → copy → rename → set → default → drop), so a field
//! read from a stream map is traced back to the step that wrote it.

use std::collections::{BTreeMap, BTreeSet};

use decyra_model::pipeline::PipelineSpec;
use serde_json::{Map, Value};

use super::refs::{self, Ref};

/// A step: its block, part, what it reads, and what its value holds.
pub(crate) struct Step {
    pub name: String,
    pub block: String,
    pub part: Option<String>,
    pub reads: Vec<Ref>,
    /// A formula's outputs: the fields of its value.
    pub outputs: Option<BTreeSet<String>>,
    pub record: Option<Record>,
    /// Reads no text names (`nodes[…]` in a script).
    pub dynamic: bool,
}

/// A `map` step's operations.
#[derive(Default)]
pub(crate) struct Record {
    pub from: Vec<Source>,
    pub merge: Vec<Source>,
    pub keep: Option<BTreeSet<String>>,
    /// Target → source.
    pub copy: BTreeMap<String, String>,
    /// New name → old name.
    pub rename: BTreeMap<String, String>,
    pub set: BTreeSet<String>,
    pub default: BTreeSet<String>,
    pub drop: BTreeSet<String>,
}

/// A map a `map` step starts from or merges: a step, or a path into one.
pub(crate) struct Source {
    pub step: String,
    pub path: Option<String>,
}

/// Who wrote a field: the step, the field as it wrote it, and whether only
/// possibly (a merged map whose fields are not known may have it).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Writer {
    pub step: String,
    pub field: String,
    pub possible: bool,
}

pub(crate) const INPUT: &str = "event";

/// A step as written: name, block, part, condition, arguments.
struct Raw {
    name: String,
    block: String,
    part: Option<String>,
    when: Option<String>,
    args: Map<String, Value>,
}

fn raw(spec: &PipelineSpec) -> Vec<Raw> {
    if spec.steps.is_empty() {
        let raw = |n: &decyra_model::pipeline::Node| Raw {
            name: n.id.clone(),
            block: n.kind.clone(),
            part: n.part.clone(),
            when: n.when.clone(),
            args: n.config.clone(),
        };
        return spec.nodes.iter().map(raw).collect();
    }
    let raw = |s: &decyra_model::steps::Step| Raw {
        name: s.value_name().to_owned(),
        block: s.block_name().to_owned(),
        part: s.part.clone(),
        when: s.when.clone(),
        args: s.args.clone(),
    };
    spec.steps.iter().map(raw).collect()
}

/// The steps of `spec` (its `steps`, else its nodes); `script` gives a
/// script's text by name.
pub(crate) fn steps(spec: &PipelineSpec, script: &dyn Fn(&str) -> Option<String>) -> Vec<Step> {
    let raw = raw(spec);
    let names: BTreeSet<String> = raw.iter().map(|r| r.name.clone()).collect();
    let known = |name: &str| names.contains(name);
    (raw.into_iter())
        .map(|r| {
            let mut step = Step {
                name: r.name,
                block: r.block,
                part: r.part,
                reads: Vec::new(),
                outputs: None,
                record: None,
                dynamic: false,
            };
            if let Some(when) = &r.when {
                refs::expression(when, &known, &mut step.reads);
            }
            match step.block.as_str() {
                "formula" => formula(&mut step, &r.args, &known),
                "map" => map(&mut step, &r.args, &known),
                block => {
                    if block == "rhai" {
                        let text = r
                            .args
                            .get("scriptRef")
                            .and_then(Value::as_str)
                            .and_then(script);
                        step.dynamic =
                            text.is_some_and(|t| refs::script(&t, &known, &mut step.reads));
                    }
                    texts(Some(&Value::Object(r.args)), &mut |t| {
                        refs::template(t, &known, &mut step.reads);
                    });
                }
            }
            step.reads.sort();
            step.reads.dedup();
            step
        })
        .collect()
}

/// A formula's paths (a `bind` name as the step it is bound to) and outputs.
fn formula(step: &mut Step, args: &Map<String, Value>, known: &dyn Fn(&str) -> bool) {
    let bind: BTreeMap<String, String> = (args.get("bind").and_then(Value::as_object).into_iter())
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect();
    let known_bound = |name: &str| bind.get(name).map_or_else(|| known(name), |s| known(s));
    let mut found = Vec::new();
    for key in ["formula", "set"] {
        texts(args.get(key), &mut |t| {
            refs::expression(t, &known_bound, &mut found);
        });
    }
    let bound = |r: Ref| Ref {
        step: bind.get(&r.step).cloned().unwrap_or(r.step),
        ..r
    };
    step.reads.extend(found.into_iter().map(bound));
    step.outputs = Some(names(args.get("outputs")));
}

/// A `map` step's operations; its templates are its reads.
fn map(step: &mut Step, args: &Map<String, Value>, known: &dyn Fn(&str) -> bool) {
    let mut record = Record {
        from: sources(args.get("from")),
        merge: sources(args.get("merge")),
        keep: args.get("keep").map(|k| names(Some(k))),
        set: keys(args.get("set")),
        default: keys(args.get("default")),
        drop: names(args.get("drop")),
        ..Record::default()
    };
    for (key, into) in [("copy", &mut record.copy), ("rename", &mut record.rename)] {
        for (from, to) in args
            .get(key)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            into.insert(to.as_str().unwrap_or_default().to_owned(), from.clone());
        }
    }
    for key in ["set", "default"] {
        texts(args.get(key), &mut |t| {
            refs::template(t, known, &mut step.reads);
        });
    }
    step.record = Some(record);
}

/// Every text in `value`, at any depth.
fn texts(value: Option<&Value>, f: &mut dyn FnMut(&str)) {
    match value {
        Some(Value::String(t)) => f(t),
        Some(Value::Array(items)) => items.iter().for_each(|v| texts(Some(v), f)),
        Some(Value::Object(map)) => map.values().for_each(|v| texts(Some(v), f)),
        _ => {}
    }
}

fn names(value: Option<&Value>) -> BTreeSet<String> {
    let items = value.and_then(Value::as_array).into_iter().flatten();
    items.filter_map(Value::as_str).map(str::to_owned).collect()
}

fn keys(value: Option<&Value>) -> BTreeSet<String> {
    (value.and_then(Value::as_object)).map_or_else(BTreeSet::new, |m| m.keys().cloned().collect())
}

/// `x`, `x.sub` or a list of them; `${x}` as `x`.
fn sources(value: Option<&Value>) -> Vec<Source> {
    let one = |text: &str| {
        let text = text.trim().trim_start_matches("${").trim_end_matches('}');
        let text = text.strip_prefix("nodes.").unwrap_or(text);
        match text.split_once('.') {
            Some((step, path)) => Source {
                step: step.to_owned(),
                path: Some(path.to_owned()),
            },
            None => Source {
                step: text.to_owned(),
                path: None,
            },
        }
    };
    match value {
        Some(Value::String(t)) => vec![one(t)],
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(one).collect(),
        _ => Vec::new(),
    }
}
