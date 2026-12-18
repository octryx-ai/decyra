//! At a glance per profile schema and store the streams that write them
//! (their owners) and those that read them, and per profile type the steps
//! that write and read it — with the steps that may touch it because they
//! choose the type at run time among candidates that include it, and the
//! type's documentation from its schema file.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::producers::{Known, Scope};
use crate::profiles::Touch;

/// One profile a step of a stream touches.
struct Access {
    stream: String,
    step: String,
    /// The library resource the step lies in.
    resource: Option<String>,
    touch: Touch,
}

impl Access {
    fn json(&self) -> Value {
        let mut out = json!({"stream": self.stream, "step": self.step, "mode": self.touch.mode});
        if let Some(resource) = &self.resource {
            out["resource"] = json!(resource);
        }
        if let Some(reason) = &self.touch.reason {
            out["reason"] = json!(reason);
        }
        if !self.touch.candidates.is_empty() {
            out["candidates"] = json!(self.touch.candidates);
        }
        if !self.touch.source.is_empty() {
            out["source"] = json!(self.touch.source.join(", "));
        }
        if self.touch.low {
            out["confidence"] = json!("low");
        }
        out
    }

    fn reads(&self) -> bool {
        self.touch.mode == "read"
    }
}

/// `profiles` (per schema and store) and `profileTypes` (per type) of the
/// overview.
pub(crate) fn overview(known: &Known) -> (Vec<Value>, Vec<Value>) {
    let accesses = accesses(known);
    let mut schemas: BTreeMap<(String, String), Vec<&Access>> = BTreeMap::new();
    for access in &accesses {
        if let Some(schema) = &access.touch.schema {
            let key = (schema.clone(), access.touch.store.clone());
            schemas.entry(key).or_default().push(access);
        }
    }
    let (mut profiles, mut types) = (Vec::new(), Vec::new());
    for ((schema, store), list) in schemas {
        let names = known.types(&schema);
        let streams = |reads: bool| {
            let mut out: Vec<&String> = Vec::new();
            for a in list.iter().filter(|a| a.reads() == reads) {
                if !out.contains(&&a.stream) {
                    out.push(&a.stream);
                }
            }
            out
        };
        let unresolved: Vec<Value> = (list.iter())
            .filter(|a| a.touch.profile.is_none() && !a.touch.exhaustive)
            .map(|a| a.json())
            .collect();
        profiles.push(json!({"schema": schema, "store": store, "types": *names,
                             "writers": streams(false), "readers": streams(true), "unresolved": unresolved}));
        let content = known.schema(&schema);
        for name in names.iter() {
            let mut entry = of_type(&schema, &store, name, &list);
            documented(&mut entry, &content[name.as_str()]);
            types.push(entry);
        }
    }
    (profiles, types)
}

/// The type's `description`, `key` and fields with their documentation,
/// so a reader shows the schema as written.
pub(crate) fn documented(entry: &mut Value, profile: &Value) {
    if let Value::Object(doc) = decyra_model::profile_schema::describe(profile) {
        for (key, value) in doc {
            entry[key] = value;
        }
    }
}

/// The steps that write, read and may touch profile type `name`.
fn of_type(schema: &str, store: &str, name: &str, list: &[&Access]) -> Value {
    let (mut writers, mut readers, mut candidates) = (Vec::new(), Vec::new(), Vec::new());
    for access in list {
        if access.touch.profile.as_deref() == Some(name) {
            let side = if access.reads() {
                &mut readers
            } else {
                &mut writers
            };
            side.push(access.json());
        } else if access.touch.candidates.iter().any(|c| c == name) {
            candidates.push(access.json());
        }
    }
    json!({"schema": schema, "store": store, "type": name,
           "writers": writers, "readers": readers, "candidates": candidates})
}

/// Every profile every built-in block call of every stream touches.
fn accesses(known: &Known) -> Vec<Access> {
    let mut out = Vec::new();
    for stream in &known.parsed.streams {
        let mut scope = Scope::new();
        known.of_procs(&stream.procs, &mut scope, &mut Vec::new());
        known.of_procs(&stream.after, &mut scope, &mut Vec::new());
        let mut add = |trail: &[String], block: &str, body: &Value| {
            let base = block.split('@').next().unwrap_or_default();
            let step = match body {
                Value::String(name) => name.as_str(),
                _ => body.get("name").and_then(Value::as_str).unwrap_or(base),
            };
            for touch in crate::profiles::of_step(block, body, known, &scope) {
                let (stream, step) = (stream.name.clone(), step.to_owned());
                out.push(Access {
                    stream,
                    step,
                    resource: trail.last().cloned(),
                    touch,
                });
            }
        };
        for list in [&stream.procs, &stream.after] {
            crate::profile_blocks::walk(known, list, &mut Vec::new(), &mut add);
        }
    }
    out
}
