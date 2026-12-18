//! The processor's own endpoints below `/_decyra` besides the probes:
//! metrics, the variable catalog, the dependency graphs, the `OpenAPI` document, schemas, unknown fields and, with
//! `DECYRA_ENABLE_RUN`, run and simulate. They tell how the flows are built,
//! so they can get a port of their own (`DECYRA_ADMIN_LISTEN`, e.g. only for
//! the monitoring namespace) and a bearer token (`DECYRA_ADMIN_TOKEN`).

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use decyra_sdk::RESERVED_PREFIX;

use crate::http::{catalog, metrics, openapi, run, simulate};
use crate::runtime::Runtime;

/// Only loopback listeners may serve admin routes without authentication.
pub(crate) fn routes(rt: &Arc<Runtime>) -> Router<Arc<Runtime>> {
    let mut admin = Router::new()
        .route("/metrics", get(metrics))
        .route("/catalog/{pipeline}", get(catalog))
        .route("/graph/{pipeline}", get(graph))
        .route("/openapi", get(openapi))
        .route(
            "/unknown-fields",
            get(|State(rt): State<Arc<Runtime>>| async move {
                axum::Json(rt.metrics.fields.unknown.report())
            }),
        )
        .route(
            "/invalid-fields",
            get(|State(rt): State<Arc<Runtime>>| async move {
                axum::Json(rt.metrics.fields.invalid.report())
            }),
        )
        .route(
            "/schemas",
            get(|State(rt): State<Arc<Runtime>>| async move { axum::Json(rt.schemas()) }),
        );
    if rt.settings.enable_run {
        admin = admin
            .route("/run/{pipeline}", post(run))
            .route("/simulate/{pipeline}", post(simulate));
    }
    let bind = rt.settings.admin_listen.unwrap_or(rt.settings.listen);
    if rt.settings.admin_token.is_some() || !bind.ip().is_loopback() {
        admin = admin.layer(from_fn_with_state(rt.clone(), require_token));
    }
    admin
}

/// `/_decyra/graph/{pipeline}[?focus=<resource|step|field>]`: the JSON of
/// `decyra graph --format json` for the active revision.
async fn graph(
    State(rt): State<Arc<Runtime>>,
    axum::extract::Path(pipeline): axum::extract::Path<String>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(graph) = rt.current().and_then(|r| r.graphs.get(&pipeline)) else {
        return crate::answer::error(StatusCode::NOT_FOUND, "unknown pipeline");
    };
    let mut json = graph.to_json(None);
    if let Some(name) = query.get("focus") {
        match graph.focus(name) {
            Some(found) => json["focus"] = found,
            None => {
                return crate::answer::error(
                    StatusCode::NOT_FOUND,
                    "no such resource, step or field",
                );
            }
        }
    }
    axum::Json(json).into_response()
}

/// The admin port (`DECYRA_ADMIN_LISTEN`): the routes below `/_decyra`, and
/// the probes, so the port can be checked on its own.
pub fn router(rt: Arc<Runtime>) -> Router {
    let limit = DefaultBodyLimit::max(rt.settings.max_body_bytes);
    let reserved = (routes(&rt).route("/health", get(|| async { StatusCode::NO_CONTENT })))
        .route("/ready", get(crate::http::ready));
    Router::new()
        .nest(RESERVED_PREFIX, reserved)
        .layer(limit)
        .with_state(rt)
}

async fn require_token(State(rt): State<Arc<Runtime>>, request: Request, next: Next) -> Response {
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let expected = rt.settings.admin_token.as_deref().unwrap_or_default();
    if !expected.trim().is_empty() && equal(given.as_bytes(), expected.as_bytes()) {
        next.run(request).await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

/// Constant-time comparison: the time does not tell how much of a guess was right.
fn equal(given: &[u8], expected: &[u8]) -> bool {
    given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0, |acc, (a, b)| acc | (a ^ b))
            == 0
}
