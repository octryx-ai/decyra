//! What an HTTP caller gets: the pipeline's response, the entrypoint's
//! fallback, or an error with a short reason.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use decyra_sdk::RunResult;
use serde_json::{Map, Value, json};

/// The pipeline's answer, or the entrypoint's fallback when it failed,
/// missed its deadline or was shed because every continuation slot was
/// taken (why is in the log, the trace and `decyra_fallbacks_total`).
pub(crate) fn answer(
    result: RunResult,
    target: &crate::target::Target,
    arrived: Option<&(Value, Map<String, Value>)>,
) -> Response {
    let failed = matches!(
        result,
        RunResult::Timeout | RunResult::Failed { .. } | RunResult::Busy
    );
    if let (Some(fallback), true, Some((payload, meta))) = (&target.fallback, failed, arrived) {
        return fall_back(fallback, payload, meta);
    }
    let mut response = respond(result);
    if !response.status().is_success() {
        return response;
    }
    if target.empty_body {
        response = response.status().into_response();
    }
    if let Some(status) = target
        .respond_status
        .and_then(|s| StatusCode::from_u16(s).ok())
    {
        *response.status_mut() = status;
    }
    response
}

/// The entrypoint's fallback answer for what arrived (log and trace say why).
pub(crate) fn fall_back(
    fallback: &crate::target::Fallback,
    payload: &Value,
    meta: &Map<String, Value>,
) -> Response {
    tracing::Span::current().record("fallback", true);
    let status = StatusCode::from_u16(fallback.status).unwrap_or(StatusCode::OK);
    match fallback.body(payload, meta) {
        Some(body) => (status, axum::Json(body)).into_response(),
        None => status.into_response(),
    }
}

pub(crate) fn respond(result: RunResult) -> Response {
    match result {
        RunResult::Completed(Some(response)) => {
            let status = StatusCode::from_u16(response.status).unwrap_or(StatusCode::OK);
            (status, axum::Json(response.body)).into_response()
        }
        RunResult::Completed(None) => StatusCode::NO_CONTENT.into_response(),
        RunResult::Busy => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "background capacity exhausted",
        ),
        RunResult::Timeout => error(StatusCode::GATEWAY_TIMEOUT, "deadline exceeded"),
        RunResult::Failed { node } => {
            let body = json!({ "error": "execution failed", "node": node });
            (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(body)).into_response()
        }
    }
}

pub(crate) fn error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "error": message }))).into_response()
}

/// 401 with the scheme the caller should use.
pub(crate) fn unauthorized() -> Response {
    let mut response = error(StatusCode::UNAUTHORIZED, "unauthorized");
    let bearer = axum::http::HeaderValue::from_static("Bearer");
    (response.headers_mut()).insert(axum::http::header::WWW_AUTHENTICATE, bearer);
    response
}
