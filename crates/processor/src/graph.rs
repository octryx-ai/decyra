//! The dependency graph of a pipeline (`decyra graph`, `/_decyra/graph/{pipeline}`),
//! from the compiled revision: steps grouped by resource (the part a step
//! belongs to) and section, edges carrying the fields one resource reads that
//! another wrote, fields written into the stream map by two resources
//! (conflicts: their order matters), reads the texts do not name, the lanes
//! (resources at the same depth do not depend on each other) and the critical
//! path, in milliseconds when step timings are given.

mod command;
mod fields;
mod json;
mod markdown;
mod order;
mod refs;
mod render;
mod timing;
mod trace;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use decyra_model::Bundle;
use decyra_model::pipeline::PipelineSpec;

pub use command::command;
use fields::{INPUT, Step, Writer};
pub use render::render;
pub use timing::{Timings, timings};
use trace::Trace;

/// A resource: its steps in order, its section.
pub struct Resource {
    pub name: String,
    pub section: Option<String>,
    pub steps: Vec<String>,
    /// Only passes the stream map on (`map` steps that write no field).
    pub view: bool,
}

/// One edge between resources: the fields read, certainly or possibly.
#[derive(Default, Clone)]
pub struct Edge {
    pub fields: BTreeSet<String>,
    pub possible: BTreeSet<String>,
}

/// A step and what it reads: (name, block, resource, writers of its reads).
pub(crate) type StepReads = (String, String, usize, Vec<Writer>);

/// The graph of one pipeline.
pub struct Graph {
    pub pipeline: String,
    pub resources: Vec<Resource>,
    /// (writer resource, reader resource) by resource index.
    pub edges: BTreeMap<(usize, usize), Edge>,
    /// Fields each resource reads from the input.
    pub input: Vec<BTreeSet<String>>,
    /// Field → resources that write it into the stream map, in order.
    pub conflicts: BTreeMap<String, Vec<usize>>,
    /// (step, resource, why) for reads no text names.
    pub unknown: Vec<(String, usize, String)>,
    pub(crate) step_reads: Vec<StepReads>,
}

/// What a revision keeps to draw its graphs when asked: the pipelines and
/// the scripts their steps run; each graph is built once, on first use.
#[derive(Default)]
pub struct Graphs {
    pipelines: BTreeMap<String, PipelineSpec>,
    scripts: BTreeMap<String, String>,
    built: Mutex<BTreeMap<String, Arc<Graph>>>,
}

impl Graphs {
    pub fn of(bundle: &Bundle) -> Self {
        let pipelines = (bundle.pipelines.iter())
            .map(|(n, p)| (n.clone(), p.spec.clone()))
            .collect();
        let scripts = (bundle.scripts.keys())
            .filter_map(|n| Some((n.clone(), bundle.script_source(n)?.to_owned())))
            .collect();
        Self {
            pipelines,
            scripts,
            built: Mutex::default(),
        }
    }

    pub fn get(&self, pipeline: &str) -> Option<Arc<Graph>> {
        let spec = self.pipelines.get(pipeline)?;
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        let script = |s: &str| self.scripts.get(s).cloned();
        let graph = built
            .entry(pipeline.to_owned())
            .or_insert_with(|| Arc::new(build(pipeline, spec, &script)));
        Some(graph.clone())
    }
}

pub fn build(name: &str, spec: &PipelineSpec, script: &dyn Fn(&str) -> Option<String>) -> Graph {
    let steps = fields::steps(spec, script);
    let (resources, of_step) = group(spec, &steps);
    let trace = Trace::new(&steps);
    let mut graph = Graph {
        pipeline: name.to_owned(),
        input: vec![BTreeSet::new(); resources.len()],
        resources,
        edges: BTreeMap::new(),
        conflicts: BTreeMap::new(),
        unknown: Vec::new(),
        step_reads: Vec::new(),
    };
    for step in &steps {
        graph.add(step, of_step[step.name.as_str()], &trace, &of_step);
    }
    graph.conflicts = conflicts(&steps, &trace, &of_step);
    graph
}

/// The resources in order of their first step, and each step's resource.
fn group<'a>(spec: &PipelineSpec, steps: &'a [Step]) -> (Vec<Resource>, BTreeMap<&'a str, usize>) {
    let section = |label: &str| {
        spec.parts
            .iter()
            .find(|p| p.name == label)
            .and_then(|p| p.section.clone())
    };
    let mut resources: Vec<Resource> = Vec::new();
    let mut of_step = BTreeMap::new();
    for step in steps {
        let label = step.part.clone().unwrap_or_else(|| step.name.clone());
        let at = resources
            .iter()
            .position(|r| r.name == label)
            .unwrap_or_else(|| {
                let section = section(&label);
                resources.push(Resource {
                    name: label,
                    section,
                    steps: Vec::new(),
                    view: true,
                });
                resources.len() - 1
            });
        resources[at].steps.push(step.name.clone());
        let passes = (step.record.as_ref()).is_some_and(|r| {
            r.set.is_empty() && r.default.is_empty() && r.rename.is_empty() && r.copy.is_empty()
        });
        resources[at].view &= passes;
        of_step.insert(step.name.as_str(), at);
    }
    (resources, of_step)
}

impl Graph {
    /// A step's reads traced to their writers: edges from other resources,
    /// fields of the input, reads of whole maps and of `nodes[…]`.
    fn add(&mut self, step: &Step, to: usize, trace: &Trace, of_step: &BTreeMap<&str, usize>) {
        let mut writers = self.writers(step, to, trace);
        writers.sort();
        writers.dedup();
        for w in &writers {
            match of_step.get(w.step.as_str()) {
                None if w.step == INPUT => {
                    self.input[to].insert(w.field.clone());
                }
                Some(&from) if from != to => {
                    let edge = self.edges.entry((from, to)).or_default();
                    let into = if w.possible {
                        &mut edge.possible
                    } else {
                        &mut edge.fields
                    };
                    into.insert(if w.field == "*" {
                        w.step.clone()
                    } else {
                        w.field.clone()
                    });
                }
                _ => {}
            }
        }
        (self.step_reads).push((step.name.clone(), step.block.clone(), to, writers));
    }

    /// Who wrote what `step` reads; a read of a whole map with several
    /// writers and a script's `nodes[…]` are noted as reads no text names.
    fn writers(&mut self, step: &Step, to: usize, trace: &Trace) -> Vec<Writer> {
        let mut writers = Vec::new();
        for read in &step.reads {
            let found = match &read.field {
                Some(field) => trace.writers(&read.step, field),
                None => trace.all_writers(&read.step),
            };
            if read.field.is_none() && read.step != INPUT && found.len() > 1 {
                let (fields, open) = trace.fields(&read.step);
                let more = if open { " and any other" } else { "" };
                let why = format!("reads all of {} ({} fields{more})", read.step, fields.len());
                self.unknown.push((step.name.clone(), to, why));
            }
            writers.extend(found);
        }
        if step.dynamic {
            self.unknown
                .push((step.name.clone(), to, "a script reads nodes[…]".into()));
        }
        writers
    }
}

/// What a map step writes, with the resource that wrote it: the fields of
/// the steps it merges that are no maps themselves (theirs), and its own
/// set, default, rename and copy targets (its resource's).
fn writes(
    record: &fields::Record,
    at: usize,
    steps: &[Step],
    trace: &Trace,
    of_step: &BTreeMap<&str, usize>,
) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for source in record.merge.iter().filter(|s| s.path.is_none()) {
        if steps
            .iter()
            .any(|s| s.name == source.step && s.record.is_none())
        {
            let by = of_step.get(source.step.as_str()).copied().unwrap_or(at);
            out.extend(trace.fields(&source.step).0.into_iter().map(|f| (f, by)));
        }
    }
    let own = (record.set.iter())
        .chain(&record.default)
        .chain(record.rename.keys())
        .chain(record.copy.keys());
    out.extend(own.map(|f| (f.clone(), at)));
    out
}

/// Fields that steps of two or more resources write into the stream map and
/// that stay there after their resource (a field its own resource drops
/// again is a helper, not a conflict). A field passed on (`from`) is no
/// write, nor one written into a map no later map continues.
fn conflicts(
    steps: &[Step],
    trace: &Trace,
    of_step: &BTreeMap<&str, usize>,
) -> BTreeMap<String, Vec<usize>> {
    // the stream map goes on in the maps that start from or merge it; a map nothing continues (a CUC's inputs
    // under its own names) is read where it is and writes nothing into the stream
    let continued: std::collections::BTreeSet<&str> =
        (steps.iter().filter_map(|s| s.record.as_ref()))
            .flat_map(|r| r.from.iter().chain(&r.merge).map(|src| src.step.as_str()))
            .collect();
    let mut written: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, step) in steps.iter().enumerate() {
        let Some(record) = step
            .record
            .as_ref()
            .filter(|_| continued.contains(step.name.as_str()))
        else {
            continue;
        };
        let at = of_step[step.name.as_str()];
        let dropped_later = |field: &str| {
            (steps[i + 1..]
                .iter()
                .take_while(|s| of_step[s.name.as_str()] == at))
            .any(|s| s.record.as_ref().is_some_and(|r| r.drop.contains(field)))
        };
        for (field, by) in writes(record, at, steps, trace, of_step) {
            if !record.drop.contains(&field) && !dropped_later(&field) {
                let list = written.entry(field).or_default();
                if !list.contains(&by) {
                    list.push(by);
                }
            }
        }
    }
    written.retain(|_, by| by.len() > 1);
    written
}
