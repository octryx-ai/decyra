//! What the studio's editor needs besides checks: the variable catalogs,
//! the blocks with their contracts, the JSON Schema of a document, and what
//! a new block version breaks.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use decyra_model::block::{BlockSpec, breaking_changes, semver};
use serde::Deserialize;
use serde_json::{Value, json};

use super::draft::Draft;
use super::{Bench, authorized, problem, with_draft};

/// Variable catalogs, the blocks with their contracts, the node schemas.
pub(super) async fn catalog(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(draft): Json<Draft>,
) -> Response {
    let rt = bench.rt.clone();
    with_draft(&bench, &headers, &draft, |loaded| async move {
        let revision = loaded.revision(&rt).await?;
        let bundle = loaded.bundle(&rt).await?;
        let blocks: Vec<Value> = bundle
            .blocks
            .iter()
            .map(|(key, b)| block(key, &b.spec))
            .collect();
        Ok(json!({"pipelines": revision.catalogs(), "blocks": blocks, "schemas": rt.schemas(), "openapi": revision.openapi()}))
    })
    .await
}

/// The formula functions with their signatures, docs and examples
/// (`docs/formula/catalog.json`): the platform's.
#[cfg(feature = "formula")]
pub(super) async fn formulas(State(bench): State<Arc<Bench>>, headers: HeaderMap) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match decyra_calc::catalog(&std::collections::BTreeMap::new()) {
        Ok(catalog) => Json(catalog).into_response(),
        Err(why) => problem(StatusCode::INTERNAL_SERVER_ERROR, &anyhow::anyhow!(why)),
    }
}

/// As `formulas`, with the library functions of the draft.
#[cfg(feature = "formula")]
pub(super) async fn draft_formulas(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(draft): Json<Draft>,
) -> Response {
    let rt = bench.rt.clone();
    with_draft(&bench, &headers, &draft, |loaded| async move {
        let bundle = loaded.bundle(&rt).await?;
        decyra_calc::catalog(&bundle.files).map_err(anyhow::Error::msg)
    })
    .await
}

/// The JSON Schema of a document of the draft, for the studio's editor: with
/// the step forms of the draft's plugin blocks, without them when those do
/// not load. A draft with errors gets one too; then the editor needs it most.
pub(super) async fn schema(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(draft): Json<Draft>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let loaded = match bench.drafts.get(&bench.rt, &draft) {
        Ok(loaded) => loaded,
        // A project form that does not compile: the schema of its files.
        Err(error) if error.is::<decyra_model::LoadError>() => {
            match draft.write(&std::env::temp_dir()) {
                Ok(written) => return Json(bench.rt.bundle_schema(written.path())).into_response(),
                Err(error) => return problem(StatusCode::BAD_REQUEST, &error),
            }
        }
        Err(error) => return problem(StatusCode::BAD_REQUEST, &error),
    };
    // Plugin files kept in the artifact store come in with the preparation.
    let prepared = bench.rt.prepare(loaded.dir(), true).await.ok();
    let schema = bench.rt.bundle_schema(loaded.dir());
    drop(prepared);
    bench.rt.collect_artifacts(None).await;
    Json(schema).into_response()
}

fn block(key: &str, spec: &BlockSpec) -> Value {
    let fields = |f: &std::collections::BTreeMap<String, decyra_model::block::Field>| {
        f.iter().map(|(n, f)| (n.clone(), json!({"type": format!("{:?}", f.kind).to_lowercase(), "unit": f.unit, "optional": f.optional, "description": f.description}))).collect::<serde_json::Map<_, _>>()
    };
    let settings: serde_json::Map<String, Value> = spec.settings.iter().map(|(n, s)| (n.clone(), json!({"type": format!("{:?}", s.kind).to_lowercase(), "default": s.default, "tenantProperty": format!("{:?}", s.tenant_property).to_lowercase(), "unit": s.unit, "description": s.description}))).collect();
    json!({"key": key, "library": spec.library, "version": spec.version, "title": spec.title, "sentence": spec.sentence, "inputs": fields(&spec.inputs), "outputs": fields(&spec.outputs), "settings": settings, "tests": spec.tests.len()})
}

#[derive(Deserialize)]
pub(super) struct BlockChanges {
    old: BlockSpec,
    new: BlockSpec,
}

/// What a new block version breaks, and whether its version says so.
pub(super) async fn block_changes(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(request): Json<BlockChanges>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let breaking = breaking_changes(&request.old, &request.new);
    let major = |v: &str| semver(v).map(|(major, _, _)| major);
    let version_ok =
        breaking.is_empty() || major(&request.new.version) > major(&request.old.version);
    Json(json!({"breaking": breaking, "versionOk": version_ok})).into_response()
}
