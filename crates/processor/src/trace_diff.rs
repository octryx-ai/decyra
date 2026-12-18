//! `decyra trace-diff <a.json> <b.json>`: where two runs part.
//! `a` is a trace (`?trace=steps`: the answer with `trace`, or the bare
//! list); `b` is a trace too, or an expected map `{<step>: value}` that
//! states only what it cares about (as a test case's `values`). Every step
//! of `a` whose value differs is listed with all its differing fields, the
//! first one named apart; steps that ran on one side only are listed apart
//! and are no value difference. Globs leave out fields and whole steps.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

mod cli;
mod fields;

pub use cli::{command, text};

/// What the comparison leaves out: fields (`step.field.…`) and whole steps,
/// by glob (`*` any characters, `?` one). A left-out field takes everything
/// below it along.
#[derive(Debug, Default)]
pub struct Ignore {
    fields: Vec<glob::Pattern>,
    nodes: Vec<glob::Pattern>,
}

impl Ignore {
    pub fn new(fields: &[String], nodes: &[String]) -> Result<Self> {
        let compile = |globs: &[String]| -> Result<Vec<glob::Pattern>> {
            (globs.iter())
                .map(|g| glob::Pattern::new(g).with_context(|| format!("glob '{g}'")))
                .collect()
        };
        Ok(Self {
            fields: compile(fields)?,
            nodes: compile(nodes)?,
        })
    }

    fn field(&self, path: &str) -> bool {
        self.fields.iter().any(|g| g.matches(path))
    }

    fn node(&self, name: &str) -> bool {
        self.nodes.iter().any(|g| g.matches(name))
    }
}

/// `{"compared": <steps of a compared>, "first": <difference> | null,
/// "remaining": <count>, "others": [<difference>, …], "onlyA": [<step>],
/// "onlyB": [<step>], "ignoredSteps": <steps of a left out>}`. A difference
/// is `{node, index, place, field, a, b, fields: [{field, a, b}]}`, where
/// `field`, `a` and `b` repeat its first differing field; a side without
/// the field has no value.
pub fn diff(a: &Value, b: &Value, ignore: &Ignore) -> Result<Value> {
    let Some(steps) = trace_of(a) else {
        bail!("a is not a trace (an answer with `trace` or a list of steps)");
    };
    let found = match trace_of(b) {
        Some(theirs) => against_trace(steps, theirs, ignore),
        None => match b.as_object() {
            Some(expected) => against_expected(steps, expected, ignore),
            None => bail!("b is neither a trace nor an expected map"),
        },
    };
    let mut differing = found.differing.into_iter();
    let first = differing.next();
    let others: Vec<Value> = differing.collect();
    Ok(json!({
        "compared": steps.len() - found.ignored,
        "first": first,
        "remaining": others.len(),
        "others": others,
        "onlyA": found.only_a,
        "onlyB": found.only_b,
        "ignoredSteps": found.ignored,
    }))
}

#[derive(Default)]
struct Found {
    differing: Vec<Value>,
    only_a: Vec<Value>,
    only_b: Vec<Value>,
    ignored: usize,
}

fn trace_of(document: &Value) -> Option<&Vec<Value>> {
    document
        .as_array()
        .or_else(|| document.get("trace").and_then(Value::as_array))
}

fn name(step: &Value) -> &str {
    step["node"].as_str().unwrap_or_default()
}

/// Steps are matched by name: lanes may finish in another order.
fn against_trace(ours: &[Value], theirs: &[Value], ignore: &Ignore) -> Found {
    let by_name: HashMap<&str, &Value> = theirs.iter().map(|s| (name(s), s)).collect();
    let mut found = Found::default();
    for (index, step) in ours.iter().enumerate() {
        if ignore.node(name(step)) {
            found.ignored += 1;
            continue;
        }
        let Some(other) = by_name.get(name(step)) else {
            found.only_a.push(side(Some(index), step));
            continue;
        };
        let mut fields = Vec::new();
        if step["outcome"] != other["outcome"] {
            let (a, b) = (&step["outcome"], &other["outcome"]);
            fields.push(fields::field("outcome", Some(a), Some(b)));
        }
        fields::collect(
            &step["wrote"],
            &other["wrote"],
            "",
            false,
            ignore,
            &mut fields,
        );
        if !fields.is_empty() {
            found.differing.push(difference(Some(index), step, fields));
        }
    }
    let ran: HashSet<&str> = ours.iter().map(name).collect();
    let missing = (theirs.iter()).filter(|s| !ran.contains(name(s)) && !ignore.node(name(s)));
    found.only_b = missing.map(|s| side(None, s)).collect();
    found
}

/// Only what `expected` states is compared; a stated step that never ran
/// is a difference (the expectation says it runs), not a one-sided step.
fn against_expected(ours: &[Value], expected: &Map<String, Value>, ignore: &Ignore) -> Found {
    let mut found = Found::default();
    for (index, step) in ours.iter().enumerate() {
        let node = name(step);
        if ignore.node(node) {
            found.ignored += 1;
            continue;
        }
        let (Some(wanted), Some(wrote)) = (expected.get(node), step["wrote"].get(node)) else {
            continue;
        };
        let mut fields = Vec::new();
        if !ignore.field(node) {
            fields::collect(wrote, wanted, node, true, ignore, &mut fields);
        }
        if !fields.is_empty() {
            found.differing.push(difference(Some(index), step, fields));
        }
    }
    let ran: HashSet<&str> = ours.iter().map(name).collect();
    let missing = (expected.keys()).filter(|n| !ran.contains(n.as_str()) && !ignore.node(n));
    found.differing.extend(missing.map(|n| {
        json!({"node": n, "field": n, "a": "(did not run)", "b": expected[n],
               "fields": [{"field": n, "a": "(did not run)", "b": expected[n]}]})
    }));
    found
}

/// A step of one side only: its name, its position in `a`, its place.
fn side(index: Option<usize>, step: &Value) -> Value {
    let mut found = json!({"node": step["node"]});
    if let Some(index) = index {
        found["index"] = json!(index);
    }
    if let Some(place) = step.get("place") {
        found["place"] = place.clone();
    }
    found
}

/// One differing step with all its differing fields (`fields` is not
/// empty); the first is repeated as `field`, `a`, `b`.
fn difference(index: Option<usize>, step: &Value, fields: Vec<Value>) -> Value {
    let mut found = side(index, step);
    for key in ["field", "a", "b"] {
        if let Some(value) = fields[0].get(key) {
            found[key] = value.clone();
        }
    }
    found["fields"] = Value::Array(fields);
    found
}
