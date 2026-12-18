//! The stream model for flow charts (`decyra_authoring`): `GET /streams`
//! and `GET /streams/{name}/model` describe the solution in the authoring
//! form at `DECYRA_BUNDLE`; `POST /streams` the one a draft sends (its
//! files), with the model of every stream under `streamModels` (`models`
//! stays the overview's trained models of `server.yaml`).

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use super::draft::Draft;
use super::{Bench, authorized, problem};

pub(super) async fn overview(State(bench): State<Arc<Bench>>, headers: HeaderMap) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let dir = bench.rt.settings.bundle.clone();
    answer(tokio::task::spawn_blocking(move || crate::authoring::overview(&dir).map(Some)).await)
}

pub(super) async fn model(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let dir = bench.rt.settings.bundle.clone();
    answer(tokio::task::spawn_blocking(move || decyra_authoring::stream_model(&dir, &name)).await)
}

pub(super) async fn draft(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(draft): Json<Draft>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let written = match draft.write(&std::env::temp_dir()) {
        Ok(written) => written,
        Err(error) => return problem(StatusCode::BAD_REQUEST, &error),
    };
    let dir = match draft.root(written.path()) {
        Ok(dir) => dir,
        Err(error) => return problem(StatusCode::BAD_REQUEST, &error),
    };
    let found = tokio::task::spawn_blocking(move || everything(&dir).map(Some)).await;
    drop(written);
    answer(found)
}

/// The overview with the model of each of its streams under `streamModels`.
fn everything(dir: &std::path::Path) -> Result<Value, Vec<decyra_model::Diagnostic>> {
    let mut overview = crate::authoring::overview(dir)?;
    let names: Vec<String> = (overview["streams"].as_array().into_iter().flatten())
        .filter_map(|s| s["name"].as_str().map(str::to_owned))
        .collect();
    let mut models = Map::new();
    for name in names {
        if let Some(model) = decyra_authoring::stream_model(dir, &name)? {
            models.insert(name, model);
        }
    }
    overview["streamModels"] = Value::Object(models);
    Ok(overview)
}

type Found = Result<Result<Option<Value>, Vec<decyra_model::Diagnostic>>, tokio::task::JoinError>;

fn answer(found: Found) -> Response {
    match found {
        Ok(Ok(Some(value))) => Json(value).into_response(),
        Ok(Ok(None)) => (
            StatusCode::NOT_FOUND,
            Json(json!({"problems": [{"message": "no such stream"}]})),
        )
            .into_response(),
        Ok(Err(diagnostics)) => {
            let error = anyhow::Error::new(decyra_model::LoadError { diagnostics });
            problem(StatusCode::UNPROCESSABLE_ENTITY, &error)
        }
        Err(error) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            &anyhow::Error::new(error),
        ),
    }
}
