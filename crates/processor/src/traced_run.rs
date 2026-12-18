//! `POST /_decyra/run/{pipeline}?trace=steps`: a real run (effects
//! included, the part after the response awaited) that answers its result
//! and every step it ran (`crate::step_trace`). Values are masked with the
//! input contract the simulation would apply (the run itself takes the
//! payload as sent, as without trace); without the bundle to read it from,
//! no trace is given. The bundle is read once per release, and reading it
//! and rendering the trace run off the runtime's workers: neither counts
//! against the run's deadline, so neither may hold a worker that requests
//! need (under load a traced run otherwise held one for minutes).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::anyhow;
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use decyra_engine::{Event, Plan, run_traced};
use decyra_model::pipeline::Node;
use decyra_sdk::RunResult;
use serde_json::{Map, Value, json};

use crate::answer::error;
use crate::contract::{Masked, mask};
use crate::dispatch;
use crate::runtime::Runtime;

/// `{result: {status, body} | {status, error, node?}, trace: […]}`, and
/// `traceTruncated: true` when the trace limit cut values.
pub(crate) async fn run(
    rt: &Arc<Runtime>,
    pipeline: &str,
    plan: Arc<Plan>,
    mut event: Event,
) -> Response {
    // Each part has the pipeline's timeoutMs: reading the bundle, the run
    // (its own deadlines), rendering the trace.
    let budget = plan.timeout();
    let (shared, name, payload) = (Arc::clone(rt), pipeline.to_owned(), event.payload.clone());
    let read = tokio::task::spawn_blocking(move || context(&shared, &name, &payload));
    let Ok(read) = tokio::time::timeout(budget, read).await else {
        let late = "deadline exceeded while reading the bundle for the trace";
        return error(StatusCode::GATEWAY_TIMEOUT, late);
    };
    let (nodes, masks) = match read.map_err(anyhow::Error::new).and_then(|c| c) {
        Ok(context) => context,
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, &format!("no trace: {e:#}")),
    };
    dispatch::with_sources(rt, &mut event);
    let began = Instant::now();
    let traced = run_traced(plan.clone(), event, &Map::new()).await;
    let result = match traced.result {
        Ok(done) => RunResult::Completed(done.response),
        Err(e) => dispatch::failed(&plan, e),
    };
    let result = dispatch::count(rt, &plan, result, began.elapsed());
    answer(budget, traced.steps, (nodes, masks), result).await
}

/// The answer: the result and the rendered trace, rendered on the blocking
/// pool within `budget`.
async fn answer(
    budget: std::time::Duration,
    steps: Vec<decyra_engine::Step>,
    (nodes, masks): (Vec<Node>, Vec<Masked>),
    result: RunResult,
) -> Response {
    let body = tokio::task::spawn_blocking(move || {
        let (trace, cut) = crate::step_trace::render(&steps, &nodes, &masks);
        let mut result = outcome(result);
        mask(&mut result, &masks);
        let mut body = json!({"result": result, "trace": trace});
        if cut {
            body["traceTruncated"] = json!(true);
        }
        serde_json::to_vec(&body).unwrap_or_default()
    });
    match tokio::time::timeout(budget, body).await {
        Ok(Ok(body)) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response(),
        Ok(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("trace: {e}")),
        Err(_) => error(
            StatusCode::GATEWAY_TIMEOUT,
            "deadline exceeded while rendering the trace",
        ),
    }
}

/// The bundle of the active release (its folder and revision digest: a
/// folder reloaded in place is another revision), read once per release.
type Read = (PathBuf, String, Arc<decyra_model::Bundle>);
static READ: Mutex<Option<Read>> = Mutex::new(None);

fn bundle(rt: &Runtime, dir: &std::path::Path) -> anyhow::Result<Arc<decyra_model::Bundle>> {
    let digest = rt.current().map_or_else(String::new, |r| r.digest.clone());
    let same = |(d, g, _): &&Read| d == dir && *g == digest;
    let cached = READ
        .lock()
        .ok()
        .and_then(|r| r.as_ref().filter(same).map(|(.., b)| Arc::clone(b)));
    if let Some(bundle) = cached {
        return Ok(bundle);
    }
    let bundle = Arc::new(rt.secrets().load(dir)?);
    if let Ok(mut read) = READ.lock() {
        *read = Some((dir.to_path_buf(), digest, Arc::clone(&bundle)));
    }
    Ok(bundle)
}

/// The pipeline's nodes and the masks of the payload, from the bundle of
/// the active release.
fn context(
    rt: &Runtime,
    pipeline: &str,
    payload: &Value,
) -> anyhow::Result<(Vec<Node>, Vec<Masked>)> {
    let dir = rt
        .bundle_dir()
        .ok_or_else(|| anyhow!("no active release"))?;
    let bundle = bundle(rt, &dir)?;
    let nodes = (bundle.pipelines.get(pipeline)).map(|p| p.spec.nodes.clone());
    let contract = crate::record::contract(&bundle, pipeline, &Map::new(), &rt.registry)?;
    let Some(contract) = contract else {
        return Ok((nodes.unwrap_or_default(), Vec::new()));
    };
    // A manual run takes the payload as sent; a step may still normalize
    // a value, so both forms are masked.
    let mut masks = contract.masks(payload);
    let mut normalized = Event {
        payload: payload.clone(),
        meta: Map::new(),
    };
    if contract.apply(&mut normalized).is_ok() {
        masks.extend(contract.masks(&normalized.payload));
    }
    Ok((nodes.unwrap_or_default(), masks))
}

/// The result as the plain run answers it, with its status.
fn outcome(result: RunResult) -> Value {
    match result {
        RunResult::Completed(Some(response)) => {
            json!({"status": response.status, "body": response.body})
        }
        RunResult::Completed(None) => json!({"status": 204}),
        RunResult::Busy => json!({"status": 503, "error": "background capacity exhausted"}),
        RunResult::Timeout => json!({"status": 504, "error": "deadline exceeded"}),
        RunResult::Failed { node } => {
            json!({"status": 500, "error": "execution failed", "node": node})
        }
    }
}

/// `?trace=steps&path=<path>`: the body as the HTTP entrypoint at `path`
/// (POST) takes it — input names, `set`, contract — traced.
pub(crate) async fn run_as_entry(rt: &Arc<Runtime>, path: &str, body: &Bytes) -> Response {
    let Some(revision) = rt.current() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "no active revision");
    };
    let Some((route, _)) = revision.route("POST", path) else {
        return error(StatusCode::NOT_FOUND, "no entrypoint for this route");
    };
    let meta = Map::from_iter([
        ("entrypoint".to_owned(), json!(route.entrypoint)),
        ("path".to_owned(), json!(path)),
    ]);
    match crate::serve::event_of(route, meta, body) {
        Ok((plan, event)) => run(rt, &plan.name.clone(), plan, event).await,
        Err(reason) => error(StatusCode::BAD_REQUEST, &reason),
    }
}
