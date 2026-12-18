//! `/profile-changes`: what a draft changes in a file a module reads,
//! against the active release's version, checked by the module that reads
//! it (`ChangeCheck`); with the draft, where it reads each name.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::coded::Coded;
use super::draft::Draft;
use super::usage::Usage;
use super::{Bench, authorized, problem};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChangesRequest {
    /// The active release's version; `null` or absent for a new file.
    #[serde(default)]
    old: Value,
    new: Value,
    /// The file's path in the draft: only pipelines that use it are searched.
    schema_ref: Option<String>,
    #[serde(flatten)]
    draft: Draft,
}

pub(super) async fn profile_changes(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(request): Json<ChangesRequest>,
) -> Response {
    let answer = changes(&bench, &headers, "profile", &request).await;
    bench.rt.collect_artifacts(None).await;
    answer
}

async fn changes(
    bench: &Bench,
    headers: &HeaderMap,
    kind: &str,
    request: &ChangesRequest,
) -> Response {
    if !authorized(bench, headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(check) = bench.rt.registry.change_check_of(kind) else {
        let message = format!("no module of this processor checks {kind} files");
        let error = Coded::new("workbench.changes.noModule", json!({"kind": kind}), message);
        let error = anyhow::Error::new(error);
        return problem(StatusCode::NOT_FOUND, &error);
    };
    let usage = match usage(bench, request).await {
        Ok(usage) => usage,
        Err(error) => return problem(StatusCode::UNPROCESSABLE_ENTITY, &error),
    };
    let old = (!request.old.is_null()).then_some(&request.old);
    match check.compare(old, &request.new, &|name| usage.find(name)) {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => problem(StatusCode::UNPROCESSABLE_ENTITY, &anyhow::anyhow!(error)),
    }
}

/// Where the draft reads names; nothing without a draft.
async fn usage(bench: &Bench, request: &ChangesRequest) -> anyhow::Result<Usage> {
    if request.draft.files.is_empty() && request.draft.binaries.is_empty() {
        return Ok(Usage::default());
    }
    let loaded = bench.drafts.get(&bench.rt, &request.draft)?;
    let _prepared = bench.rt.prepare(loaded.dir(), true).await?;
    let bundle = loaded.bundle(&bench.rt).await?;
    Ok(Usage::index(&bundle, request.schema_ref.as_deref()))
}
