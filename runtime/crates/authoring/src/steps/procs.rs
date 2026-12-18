//! A `steps:` list as the processors the rest of the compiler reads, each
//! at the step it comes from.

use decyra_model::Code;
use serde_json::{Map, Value};

use crate::fields::{At, Problems};
use crate::procs::{Proc, procs};

/// The processors of a `steps:` list (`crate::steps`), each at the step it
/// comes from; `ns` names its versions, `start` is the stream it reads,
/// `end` the name of its last version.
pub(crate) fn of_steps(
    steps: &Value,
    names: (&str, &str, Option<&str>),
    at: &At,
    p: &mut Problems,
) -> Vec<Proc> {
    let (ns, start, end) = names;
    match super::lower(steps, ns, start, end) {
        Err(e) => {
            p.push(at.problem(Code::Authoring, e));
            Vec::new()
        }
        Ok(lowered) => (lowered.iter()).filter_map(|l| proc(l, at, p)).collect(),
    }
}

/// The processor of a lowered step at its place; a `parallel` step a
/// branch of its lanes.
fn proc(l: &super::Lowered, at: &At, p: &mut Problems) -> Option<Proc> {
    let place = (l.path.iter()).fold(at.clone(), |a, step| match step {
        super::Place::Key(k) => a.key(k),
        super::Place::Index(i) => a.index(*i),
    });
    let mut proc = crate::procs::proc(&l.proc, &place, p)?;
    if !l.lanes.is_empty() {
        let lanes = (l.lanes.iter())
            .map(|lane| lane.iter().filter_map(|l| self::proc(l, at, p)).collect())
            .collect();
        proc.kind = crate::procs::Kind::Branch(lanes);
    }
    Some(proc)
}

/// A resource's `processors`, or its `steps` written as processors that end
/// with the version named after its label.
pub(crate) fn resource_procs(
    item: &Map<String, Value>,
    label: &str,
    at: &At,
    p: &mut Problems,
) -> Vec<Proc> {
    match item.get("steps") {
        Some(steps) if !item.contains_key("processors") => {
            let ns = super::result_name(label);
            let names = (ns.as_str(), "stream", Some(ns.as_str()));
            of_steps(steps, names, &at.key("steps"), p)
        }
        _ => procs(item.get("processors"), &at.key("processors"), p),
    }
}

/// A resource in `steps:` reads the stream it is given as `stream`.
pub(crate) fn with_stream(
    item: &Map<String, Value>,
    reads: Option<Vec<String>>,
) -> Option<Vec<String>> {
    if !item.contains_key("steps") {
        return reads;
    }
    let mut reads = reads.unwrap_or_default();
    if !reads.iter().any(|r| r == "stream") {
        reads.push("stream".into());
    }
    Some(reads)
}
