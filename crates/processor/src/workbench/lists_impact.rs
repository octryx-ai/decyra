//! The effect of a planned list change (`POST /lists-impact`), for the
//! effect preview of the authoring system's list management: stored
//! requests replayed on one draft with the list generation its source
//! serves and with that generation changed in memory; per list and tenant
//! the requests replayed, those that hit the list before and after, and
//! those whose answer differs. Nothing is stored, signed or sent.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::coded::Coded;
use super::draft::Draft;
use super::{Bench, authorized, lists_replay, problem};

/// Requests replayed at most; the rest is left out and the answer limited.
pub(super) const MAX_REQUESTS: usize = 2_000;
/// Keys added and removed over all lists of one call.
const MAX_KEYS: usize = 10_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListsImpactRequest {
    pub draft: Draft,
    pub pipeline: Option<String>,
    pub entrypoint: Option<String>,
    /// Inputs `{payload, meta}` as for `/impact`.
    pub requests: Vec<Value>,
    pub lists: BTreeMap<String, ListChange>,
}

/// The change of one list; without `tenant` the entries for every tenant.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListChange {
    pub tenant: Option<String>,
    #[serde(default)]
    pub added: Vec<AddedKey>,
    #[serde(default)]
    pub removed: Vec<String>,
}

/// A key, or a key with the key type it is added under.
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum AddedKey {
    Key(String),
    Typed {
        key: String,
        #[serde(rename = "keyType")]
        key_type: String,
    },
}

pub(super) async fn lists_impact(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(mut request): Json<ListsImpactRequest>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Err(error) = refuse(&request) {
        return problem(StatusCode::BAD_REQUEST, &error.into());
    }
    let cut = request.requests.len() > MAX_REQUESTS;
    request.requests.truncate(MAX_REQUESTS);
    let replayed = replay(&bench, &request, cut).await;
    bench.rt.collect_artifacts(None).await;
    match replayed {
        Ok(value) => Json(value).into_response(),
        Err(error) if error.is::<Coded>() => problem(StatusCode::BAD_REQUEST, &error),
        Err(error) => problem(StatusCode::UNPROCESSABLE_ENTITY, &error),
    }
}

/// What is wrong with the request before the draft is read.
fn refuse(request: &ListsImpactRequest) -> Result<(), Coded> {
    if request.pipeline.is_some() == request.entrypoint.is_some() {
        let message = "name either pipeline or entrypoint";
        return Err(Coded::new("workbench.lists.target", json!({}), message));
    }
    if request.lists.is_empty() {
        let message = "lists: name at least one list change";
        return Err(Coded::new("workbench.lists.none", json!({}), message));
    }
    let keys: usize = (request.lists.values())
        .map(|c| c.added.len() + c.removed.len())
        .sum();
    if keys > MAX_KEYS {
        let message = format!("at most {MAX_KEYS} keys added and removed, got {keys}");
        let params = json!({"max": MAX_KEYS, "keys": keys});
        return Err(Coded::new("workbench.lists.tooManyKeys", params, message));
    }
    Ok(())
}

async fn replay(bench: &Bench, request: &ListsImpactRequest, cut: bool) -> anyhow::Result<Value> {
    let rt = &bench.rt;
    let loaded = bench.drafts.get(rt, &request.draft)?;
    let replayed = async {
        let _lease = rt.prepare(loaded.dir(), true).await?;
        let bundle = rt.secrets().load(loaded.dir())?;
        lists_replay::replay(rt, bundle, request, cut).await
    };
    replayed.await.map_err(|e| loaded.located(e))
}
