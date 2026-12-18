//! The trace of one run per step (`?trace=steps` on `/_decyra/run` and
//! `/_decyra/simulate`): every step that finished, in the order it
//! finished, with where it was written, its time, its outcome and the value
//! it wrote. A parity diff (`decyra trace-diff`) finds the step where two
//! runs first differ. Values are masked like the simulation masks them;
//! settings and secrets reach steps only as parameters, which the trace
//! does not show.

use decyra_engine::Step;
use decyra_model::pipeline::Node;
use serde_json::{Map, Value, json};

use crate::contract::{Masked, mask};

/// The most one value may take as JSON; larger ones become a marker.
pub const VALUE_BYTES: usize = 4 * 1024;
/// The most the steps of one trace may take as JSON; later steps keep
/// everything but their value.
pub const TRACE_BYTES: usize = 2 * 1024 * 1024;
/// How much of a cut value the marker keeps.
const HEAD_CHARS: usize = 256;

/// Whether the query asks for the trace (`trace=steps`); another value of
/// `trace` is refused.
pub(crate) fn wanted(query: Option<&str>) -> Result<bool, String> {
    let given = (query.unwrap_or_default().split('&'))
        .filter_map(|pair| pair.strip_prefix("trace="))
        .next_back();
    match given {
        None => Ok(false),
        Some("steps") => Ok(true),
        Some(other) => Err(format!("trace={other}: only trace=steps is known")),
    }
}

/// The steps as the trace shows them, and whether the total limit cut
/// values. `nodes` are the pipeline's nodes (a `data` step shows its file).
pub(crate) fn render(steps: &[Step], nodes: &[Node], masks: &[Masked]) -> (Vec<Value>, bool) {
    let mut total = 0;
    let mut cut = false;
    let mut out = Vec::with_capacity(steps.len());
    for step in steps {
        let mut wrote = wrote(step, nodes);
        mask(&mut wrote, masks);
        cap(&mut wrote);
        let mut entry = entry(step);
        let size = serde_json::to_vec(&wrote).map_or(0, |b| b.len());
        if total + size > TRACE_BYTES {
            cut = true;
            entry.insert("wrote".into(), Value::Null);
            entry.insert("truncated".into(), json!(true));
        } else {
            total += size;
            entry.insert("wrote".into(), json!({ step.node.clone(): wrote }));
        }
        out.push(Value::Object(entry));
    }
    (out, cut)
}

/// Everything of a step but its value.
fn entry(step: &Step) -> Map<String, Value> {
    let ms = (step.took.as_secs_f64() * 1e6).round() / 1e3;
    let mut entry = Map::new();
    entry.insert("node".into(), json!(step.node));
    let place = (step.authored_at.as_deref()).and_then(crate::simulate::place);
    if let Some(place) = place {
        entry.insert("place".into(), place);
    }
    if let Some(part) = &step.part {
        entry.insert("section".into(), json!(part));
    }
    entry.insert("durationMs".into(), json!(ms));
    entry.insert("outcome".into(), json!(step.outcome.as_str()));
    if let Some(message) = &step.message {
        entry.insert("error".into(), json!(message));
    }
    entry
}

/// The step's value; a `data` step's table belongs to the revision, it
/// shows its file as the simulation does.
fn wrote(step: &Step, nodes: &[Node]) -> Value {
    let data = nodes.iter().find(|n| n.id == step.node && n.kind == "data");
    match data {
        Some(node) => json!({"file": node.config.get("file").cloned().unwrap_or(Value::Null)}),
        None => step.value.clone(),
    }
}

/// Every value larger than `VALUE_BYTES` becomes
/// `{"$truncated": <bytes>, "head": "<start of its JSON>"}`; maps are cut
/// field by field, so a large stream map keeps its small fields.
pub(crate) fn cap(value: &mut Value) {
    if let Value::Object(fields) = value {
        fields.values_mut().for_each(cap);
        return;
    }
    let Ok(text) = serde_json::to_string(value) else {
        return;
    };
    if text.len() > VALUE_BYTES {
        let head: String = text.chars().take(HEAD_CHARS).collect();
        *value = json!({"$truncated": text.len(), "head": head});
    }
}

#[cfg(test)]
mod tests {
    use super::{TRACE_BYTES, VALUE_BYTES, cap, render, wanted};
    use decyra_engine::{Outcome, Step};
    use serde_json::{Value, json};

    fn step(node: &str, value: Value) -> Step {
        Step {
            node: node.into(),
            part: None,
            authored_at: None,
            took: std::time::Duration::from_micros(1500),
            outcome: Outcome::Ok,
            value,
            message: None,
        }
    }

    /// Steps past the total limit keep everything but their value.
    #[test]
    fn the_total_limit_cuts_later_values() {
        let field = "x".repeat(VALUE_BYTES - 100);
        let map: serde_json::Map<String, Value> = (0..TRACE_BYTES / VALUE_BYTES)
            .map(|i| (format!("f{i}"), json!(field)))
            .collect();
        let steps = [step("big", Value::Object(map)), step("after", json!(1))];
        let (trace, cut) = render(&steps, &[], &[]);
        assert!(!cut);
        assert_eq!(trace[1]["wrote"], json!({"after": 1}));
        assert_eq!(trace[1]["durationMs"], json!(1.5));
        let steps = [steps[0].clone(), steps[0].clone(), step("after", json!(1))];
        let (trace, cut) = render(&steps, &[], &[]);
        assert!(cut);
        assert_eq!(trace[1]["wrote"], Value::Null);
        assert_eq!(trace[1]["truncated"], json!(true));
        assert_eq!(
            trace[2]["wrote"],
            json!({"after": 1}),
            "small ones still fit"
        );
    }

    #[test]
    fn only_trace_steps_is_asked_for() {
        assert_eq!(wanted(None), Ok(false));
        assert_eq!(wanted(Some("x=1")), Ok(false));
        assert_eq!(wanted(Some("x=1&trace=steps")), Ok(true));
        assert!(wanted(Some("trace=all")).is_err());
    }

    #[test]
    fn large_values_are_cut_field_by_field() {
        let long = "x".repeat(VALUE_BYTES + 1);
        let mut value = json!({"small": 1, "map": {"long": long, "ok": "y"}});
        cap(&mut value);
        assert_eq!(value["small"], json!(1));
        assert_eq!(value["map"]["ok"], json!("y"));
        assert_eq!(value["map"]["long"]["$truncated"], json!(VALUE_BYTES + 3));
        assert_eq!(value["map"]["long"]["head"].as_str().unwrap().len(), 256);
    }
}
