//! The workbench: what the studio of the authoring system calls to check,
//! test, simulate and compare drafts (and their profile schemas) — on its own port, with a bearer
//! token, in the same version as the servers that run the flows. Drafts
//! arrive as files; nothing is written or sent outside the simulation.

mod catalog;
mod changes;
mod check;
pub(crate) mod coded;
mod compile;
mod diffpaths;
mod draft;
mod drafts;
mod impact;
#[cfg(feature = "lists")]
mod lists_impact;
#[cfg(feature = "lists")]
mod lists_replay;
#[cfg(feature = "lists")]
mod lists_tally;
mod profile_lookup;
mod streams;
mod test;
pub(crate) mod usage;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use self::draft::Draft;
pub use self::drafts::{DEFAULT_DRAFTS, DraftMetrics};
use self::drafts::{Drafts, Loaded};
use crate::runtime::Runtime;

/// Where the workbench listens, the token callers must present and the
/// largest draft it takes.
#[derive(Clone)]
pub struct WorkbenchSettings {
    pub listen: SocketAddr,
    pub token: String,
    pub max_body_bytes: usize,
    /// Loaded drafts kept for repeated calls (`DECYRA_WORKBENCH_DRAFTS`).
    pub drafts: usize,
}

impl std::fmt::Debug for WorkbenchSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkbenchSettings").finish_non_exhaustive()
    }
}

/// A request body of up to 384 MiB: `impact` carries two drafts, and model
/// files (128 MiB per draft in the authoring system) travel as text or base64.
pub const DEFAULT_MAX_BODY_BYTES: usize = 384 << 20;

struct Bench {
    rt: Arc<Runtime>,
    token: String,
    drafts: Drafts,
}

pub fn router(rt: Arc<Runtime>, token: String, max_body_bytes: usize) -> Router {
    let drafts = (rt.settings.workbench.as_ref()).map_or(DEFAULT_DRAFTS, |w| w.drafts);
    let router = Router::new()
        .route("/check", post(check::check))
        .route("/compile", post(compile::compile))
        .route("/test", post(test::test))
        .route("/simulate", post(simulate))
        .route("/impact", post(impact::impact))
        .route("/catalog", post(catalog::catalog))
        .route("/schema", post(catalog::schema))
        .route("/block-changes", post(catalog::block_changes))
        .route("/profile-changes", post(changes::profile_changes))
        .route("/streams", get(streams::overview).post(streams::draft))
        .route("/streams/{name}/model", get(streams::model))
        .route("/profiles/lookup", post(profile_lookup::lookup));
    #[cfg(feature = "lists")]
    let router = router.route("/lists-impact", post(lists_impact::lists_impact));
    #[cfg(feature = "formula")]
    let router = router.route(
        "/catalog/formulas",
        get(catalog::formulas).post(catalog::draft_formulas),
    );
    router
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .with_state(Arc::new(Bench {
            drafts: Drafts::new(drafts),
            rt,
            token,
        }))
}

/// Constant-time comparison of the bearer token.
fn authorized(bench: &Bench, headers: &HeaderMap) -> bool {
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let expected = bench.token.as_bytes();
    !bench.token.trim().is_empty()
        && given.len() == expected.len()
        && given
            .bytes()
            .zip(expected)
            .fold(0, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Runs `work` on the loaded draft when the caller may.
async fn with_draft<F, Fut>(bench: &Bench, headers: &HeaderMap, draft: &Draft, work: F) -> Response
where
    F: FnOnce(Arc<Loaded>) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    with_draft_then(bench, headers, draft, work, answer).await
}

/// As `with_draft`, with `finish` making the answer of what `work` gave.
async fn with_draft_then<F, Fut>(
    bench: &Bench,
    headers: &HeaderMap,
    draft: &Draft,
    work: F,
    finish: impl FnOnce(&Loaded, Result<Value>) -> Response,
) -> Response
where
    F: FnOnce(Arc<Loaded>) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    if !authorized(bench, headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let loaded = match bench.drafts.get(&bench.rt, draft) {
        Ok(loaded) => loaded,
        Err(error) => return problem(draft_status(&error), &error),
    };
    let prepared = match bench.rt.prepare(loaded.dir(), true).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let error = loaded.located(error.into());
            return problem(StatusCode::UNPROCESSABLE_ENTITY, &error);
        }
    };
    let outcome = work(Arc::clone(&loaded)).await;
    drop(prepared);
    bench.rt.collect_artifacts(None).await;
    finish(&loaded, outcome)
}

/// The value as it is; an error as its problems (422, or 400 for a bad
/// request).
fn answer(loaded: &Loaded, outcome: Result<Value>) -> Response {
    match outcome {
        Ok(value) => Json(value).into_response(),
        Err(error) if error.is::<coded::BadRequest>() => problem(StatusCode::BAD_REQUEST, &error),
        Err(error) => problem(StatusCode::UNPROCESSABLE_ENTITY, &loaded.located(error)),
    }
}

/// A draft that cannot be written is a bad request; one whose project form
/// does not compile has problems like any draft that does not load.
pub(crate) fn draft_status(error: &anyhow::Error) -> StatusCode {
    if error.is::<decyra_model::LoadError>() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::BAD_REQUEST
    }
}

fn problem(status: StatusCode, error: &anyhow::Error) -> Response {
    (status, Json(json!({"problems": problems(error)}))).into_response()
}

/// Every problem of a draft: load diagnostics with their place, compile
/// problems, or the error itself.
pub(crate) fn problems(error: &anyhow::Error) -> Vec<Value> {
    if let Some(Problems(all)) = error.downcast_ref::<Problems>() {
        return all.clone();
    }
    if let Some(coded) = error.downcast_ref::<coded::Coded>() {
        return vec![coded.problem()];
    }
    if let Some(coded::BadRequest(coded)) = error.downcast_ref() {
        return vec![coded.problem()];
    }
    if let Some(load) = error.downcast_ref::<decyra_model::LoadError>() {
        return load.diagnostics.iter().map(diagnostic).collect();
    }
    if let Some(decyra_artifacts::Error::Unavailable(all)) = error.downcast_ref() {
        let at = |p: &decyra_artifacts::Problem| json!({"at": p.path, "message": p.message});
        return all.iter().map(at).collect();
    }
    if let Some(compile) = error.downcast_ref::<decyra_engine::CompileError>() {
        let located = compile.diagnostics.iter().map(diagnostic);
        let shown: Vec<String> = compile
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect();
        let rest = (compile.problems.iter())
            .filter(|p| !shown.iter().any(|s| p.ends_with(s.as_str())))
            .map(|p| json!({"message": p}));
        return located.chain(rest).collect();
    }
    vec![json!({"message": format!("{error:#}")})]
}

/// A load or step problem (or a warning): stable code, place and message.
pub(crate) fn diagnostic(d: &decyra_model::Diagnostic) -> Value {
    let (line, column) = d
        .position
        .map_or((None, None), |p| (Some(p.line), Some(p.column)));
    let mut problem = json!({"code": d.code.as_str(), "at": d.at, "file": d.file, "line": line, "column": column, "message": d.message});
    if !d.params.is_empty() {
        problem["params"] = Value::Object(d.params.clone());
    }
    problem
}

/// All problems of a draft, passed on as they are.
#[derive(Debug)]
pub(crate) struct Problems(pub Vec<Value>);

impl std::fmt::Display for Problems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} problems", self.0.len())
    }
}

impl std::error::Error for Problems {}

#[derive(Deserialize)]
struct SimulateRequest {
    #[serde(flatten)]
    draft: Draft,
    pipeline: String,
    #[serde(default)]
    input: Value,
    /// Instead of `input`: events in order in one simulation (`steps`).
    inputs: Option<Vec<Value>>,
}

const MAX_STEPS: usize = 50;

async fn simulate(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(request): Json<SimulateRequest>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if (request.inputs.as_ref()).is_some_and(|i| i.is_empty() || i.len() > MAX_STEPS) {
        let message = format!("inputs: 1 to {MAX_STEPS} events");
        let error = coded::Coded::new("workbench.inputs.count", json!({"max": MAX_STEPS}), message);
        let error = anyhow::Error::new(error);
        return problem(StatusCode::BAD_REQUEST, &error);
    }
    let rt = bench.rt.clone();
    let (pipeline, input) = (request.pipeline.clone(), request.input.clone());
    let inputs = request.inputs.clone();
    with_draft(&bench, &headers, &request.draft, |loaded| async move {
        if let Some(inputs) = inputs {
            let steps = loaded.simulate(&rt, &pipeline, &inputs).await?;
            return Ok(json!({ "steps": steps }));
        }
        loaded.simulate_one(&rt, &pipeline, &input).await
    })
    .await
}
