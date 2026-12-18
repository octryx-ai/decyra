//! Impact of a change: the same requests (e.g. recent real ones the
//! authoring system kept for a while) simulated with the released and the
//! draft bundle; which answers and which node outputs differ. Volatile
//! values (timings, arrival times) never count as a change.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::coded::Coded;
use super::draft::Draft;
use super::{Bench, authorized, diffpaths, problem};

const MAX_REQUESTS: usize = 200;

#[derive(Deserialize)]
pub(super) struct ImpactRequest {
    old: Draft,
    new: Draft,
    pipeline: String,
    /// Inputs `{payload, meta}` as for a simulation.
    requests: Vec<Value>,
    /// More paths that do not count as a change (globs, `*` is one segment).
    #[serde(default)]
    ignore: Vec<String>,
}

pub(super) async fn impact(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(request): Json<ImpactRequest>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if request.requests.len() > MAX_REQUESTS {
        let message = format!("at most {MAX_REQUESTS} requests");
        let params = json!({"max": MAX_REQUESTS});
        let error = anyhow::Error::new(Coded::new("workbench.requests.tooMany", params, message));
        return problem(StatusCode::BAD_REQUEST, &error);
    }
    let compared = compare(&bench, &request).await;
    bench.rt.collect_artifacts(None).await;
    match compared {
        Ok(value) => Json(value).into_response(),
        Err(error) => problem(StatusCode::UNPROCESSABLE_ENTITY, &error),
    }
}

async fn compare(bench: &Bench, request: &ImpactRequest) -> anyhow::Result<Value> {
    let rt = &bench.rt;
    let (old, new) = (
        bench.drafts.get(rt, &request.old)?,
        bench.drafts.get(rt, &request.new)?,
    );
    let _leases = (
        (rt.prepare(old.dir(), true).await).map_err(|e| old.located(e.into()))?,
        (rt.prepare(new.dir(), true).await).map_err(|e| new.located(e.into()))?,
    );
    let pipeline = request.pipeline.as_str();
    let mut results = Vec::with_capacity(request.requests.len());
    let mut answers_changed = 0;
    for (index, input) in request.requests.iter().enumerate() {
        let before = (old.simulate_one(rt, pipeline, input).await).map_err(|e| old.located(e))?;
        let after = (new.simulate_one(rt, pipeline, input).await).map_err(|e| new.located(e))?;
        let node_paths =
            diffpaths::changed_paths("nodes", &before["nodes"], &after["nodes"], &request.ignore);
        let response_paths = diffpaths::changed_paths(
            "response",
            &before["response"],
            &after["response"],
            &request.ignore,
        );
        let nodes = node_ids(&node_paths);
        answers_changed += usize::from(!response_paths.is_empty());
        results.push(json!({
            "index": index,
            "changed": !nodes.is_empty() || !response_paths.is_empty(),
            "response": {"old": before["response"], "new": after["response"]},
            "nodes": nodes,
            "nodePaths": node_paths,
            "responsePaths": response_paths,
        }));
    }
    Ok(json!({"requests": results.len(), "answersChanged": answers_changed, "results": results}))
}

/// The ids of the nodes that `paths` name (their second segment), sorted
/// and unique.
fn node_ids(paths: &[String]) -> Vec<String> {
    let mut ids: Vec<&str> = paths
        .iter()
        .filter_map(|path| path.split('.').nth(1))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter().map(str::to_owned).collect()
}
