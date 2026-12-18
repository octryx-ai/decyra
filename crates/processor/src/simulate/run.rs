//! One simulation run per input, on a compiled bundle; with the trace per
//! step when asked for (`crate::step_trace`).

use std::sync::Arc;

use anyhow::{Result, anyhow};
use decyra_engine::{Event, Plan, Program, Simulated, Step, run_all_given, run_traced};
use decyra_model::pipeline::Node;
use decyra_sdk::Registry;
use serde_json::{Map, Value, json};

use super::shadow::Journal;

/// Each input in order; `trace` adds the steps of each run.
pub(super) async fn run(
    bundle: &decyra_model::Bundle,
    (program, journal): (&Program, &Journal),
    registry: &Registry,
    (pipeline, given): (&str, &Map<String, Value>),
    inputs: &[Value],
    trace: bool,
) -> Result<Vec<Value>> {
    let spec =
        (bundle.pipelines.get(pipeline)).ok_or_else(|| anyhow!("no pipeline '{pipeline}'"))?;
    let plan = program
        .pipeline(pipeline)
        .ok_or_else(|| anyhow!("no pipeline '{pipeline}'"))?;
    let mut steps = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let (event, masks) = event(bundle, pipeline, input, registry)?;
        let (mut run, traced) = step(plan.clone(), event, (index, input), given, trace).await?;
        // Data tables can be large; the simulation names their file instead
        // (not for values a test case gives, `crate::testing`).
        let tables = spec.spec.nodes.iter().filter(|n| n.kind == "data");
        let given_here = |n: &&Node| crate::testing::is_given(n) || given.contains_key(&n.id);
        for node in tables.filter(|n| !given_here(n)) {
            let file = node.config.get("file").cloned().unwrap_or(Value::Null);
            run.outputs.insert(node.id.clone(), json!({ "file": file }));
        }
        let (writes, published) = journal.take();
        let (sources, places) = super::authored::of(&spec.spec.nodes, &run.timings);
        let mut result = json!({
            "response": run.response.map(|r| json!({"status": r.status, "body": r.body})),
            "parts": crate::record::parts(&spec.spec),
            "nodes": run.outputs,
            "timings": run.timings,
            "writes": writes,
            "published": published,
            "sources": sources,
            "places": places,
        });
        crate::contract::mask(&mut result, &masks);
        if trace {
            let (trace, cut) = crate::step_trace::render(&traced, &spec.spec.nodes, &masks);
            result["trace"] = Value::Array(trace);
            if cut {
                result["traceTruncated"] = json!(true);
            }
        }
        steps.push(result);
    }
    Ok(steps)
}

/// Runs one step; the same input draws the same `random()` numbers, so
/// tests and the comparison of two bundles (`impact`) repeat. Only a
/// traced run keeps its steps.
async fn step(
    plan: Arc<Plan>,
    event: Event,
    (index, input): (usize, &Value),
    given: &Map<String, Value>,
    trace: bool,
) -> Result<(Simulated, Vec<Step>)> {
    let seed = decyra_sdk::random::seed(&format!("{index}:{input}"));
    if !trace {
        let run = run_all_given(plan, event, given);
        return Ok((decyra_sdk::random::seeded(seed, run).await?, Vec::new()));
    }
    let traced = decyra_sdk::random::seeded(seed, run_traced(plan, event, given)).await;
    Ok((traced.result?, traced.steps))
}

/// The event as live traffic would bring it: `meta.simulation` set, the
/// input contract applied; and how to mask its sensitive values.
fn event(
    bundle: &decyra_model::Bundle,
    pipeline: &str,
    input: &Value,
    registry: &Registry,
) -> Result<(Event, Vec<crate::contract::Masked>)> {
    let mut meta: Map<String, Value> = input
        .get("meta")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    meta.insert("simulation".into(), json!(true));
    let payload = input.get("payload").cloned().unwrap_or(Value::Null);
    let mut event = Event { payload, meta };
    let Some(contract) = crate::record::contract(bundle, pipeline, &event.meta, registry)? else {
        return Ok((event, Vec::new()));
    };
    contract.apply(&mut event).map_err(|e| anyhow!(e))?;
    let masks = contract.masks(&event.payload);
    Ok((event, masks))
}
