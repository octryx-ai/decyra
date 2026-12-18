//! HTTP: bundle entrypoints are matched at runtime against the active
//! revision; processor endpoints live below `/_decyra`.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use decyra_engine::Event;
use decyra_sdk::{Mode, RESERVED_PREFIX, RunResult};
use serde_json::{Map, Value, json};
use tracing::{Instrument, info_span};

use crate::answer::{error, respond, unauthorized};
use crate::dispatch;
use crate::listener::ClientCert;
use crate::revision::Route;
use crate::runtime::Runtime;

/// The request port: entrypoints, and below `/_decyra` the probes; the
/// other processor endpoints too unless they have a port of their own
/// (`DECYRA_ADMIN_LISTEN`, `crate::admin`).
pub fn router(rt: Arc<Runtime>) -> Router {
    let probes = Router::new()
        .route("/health", get(|| async { StatusCode::NO_CONTENT }))
        .route("/ready", get(ready));
    let reserved = if rt.settings.admin_listen.is_some() {
        probes
    } else {
        probes.merge(crate::admin::routes(&rt))
    };
    let limit = DefaultBodyLimit::max(rt.settings.max_body_bytes);
    Router::new()
        .nest(RESERVED_PREFIX, reserved)
        .fallback(entry)
        .layer(limit)
        .with_state(rt)
}

pub(crate) async fn ready(State(rt): State<Arc<Runtime>>) -> StatusCode {
    if rt.is_ready() {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

/// The `OpenAPI` document of the active revision's HTTP entrypoints.
pub(crate) async fn openapi(State(rt): State<Arc<Runtime>>) -> Response {
    match rt.current() {
        Some(revision) => axum::Json(revision.openapi()).into_response(),
        None => error(StatusCode::SERVICE_UNAVAILABLE, "no active revision"),
    }
}

/// The variable catalog of a pipeline of the active revision.
pub(crate) async fn catalog(
    State(rt): State<Arc<Runtime>>,
    Path(pipeline): Path<String>,
) -> Response {
    let catalog = rt.current().and_then(|r| r.catalog(&pipeline).cloned());
    match catalog {
        Some(catalog) => axum::Json(catalog).into_response(),
        None => error(StatusCode::NOT_FOUND, "unknown pipeline"),
    }
}

pub(crate) async fn metrics(State(rt): State<Arc<Runtime>>) -> String {
    rt.metrics.encode()
}

async fn entry(
    State(rt): State<Arc<Runtime>>,
    client: Option<Extension<ClientCert>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(revision) = rt.current() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "no active revision");
    };
    let Some((route, params)) = revision.route(method.as_str(), uri.path()) else {
        return error(StatusCode::NOT_FOUND, "no entrypoint for this route");
    };
    let span = info_span!(
        "http",
        method = %method,
        entrypoint = %route.entrypoint,
        fallback = tracing::field::Empty,
    );
    crate::telemetry::continue_trace(&span, &headers);
    let _in_flight = rt.metrics.traffic.enter(&route.entrypoint);
    let request = Call {
        uri: &uri,
        headers: &headers,
        client: client.map(|Extension(c)| c),
        cap: revision.serving.max_parallel,
    };
    handle(&rt, route, params, request, body)
        .instrument(span)
        .await
}

/// What a request brings besides its body.
struct Call<'a> {
    uri: &'a Uri,
    headers: &'a HeaderMap,
    /// The verified client certificate of the connection (mTLS).
    client: Option<ClientCert>,
    /// The listener's `maxParallel`.
    cap: Option<usize>,
}

async fn handle(
    rt: &Arc<Runtime>,
    route: &Route,
    params: Vec<(String, String)>,
    call: Call<'_>,
    body: Bytes,
) -> Response {
    let Ok(auth) = authorize(route, call.headers).await else {
        return unauthorized();
    };
    // Before the body: a fallback for unreadable input still sees `meta`.
    let auth = with_client(auth, call.client.as_ref());
    let meta = meta_of(route, call.uri, params, auth);
    let traffic = &rt.metrics.traffic;
    // Over the cap nothing runs: the answer is the one of a shed request.
    let on_port = traffic.on_port(&route.entrypoint, call.cap);
    let admitted = on_port.is_some();
    let mut timing = None;
    let mut response = crate::serve::serve(route, meta, &body, Some(traffic), |plan, event| {
        let timing = &mut timing;
        async move {
            if !admitted {
                return RunResult::Busy;
            }
            let pool = route.target.pool.as_ref();
            let (result, took) = dispatch::execute_in(rt, plan, event, Mode::Detach, pool).await;
            *timing = Some(took);
            result
        }
    })
    .await;
    if let (true, Some(timing)) = (route.target.server_timing, &timing) {
        add_timing(&mut response, timing);
    }
    response
}

/// What scripts see as `meta` of an HTTP event.
fn meta_of(
    route: &Route,
    uri: &Uri,
    params: Vec<(String, String)>,
    auth: Option<Value>,
) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("entrypoint".into(), json!(route.entrypoint));
    meta.insert("path".into(), json!(uri.path()));
    let params = params.into_iter().map(|(k, v)| (k, json!(v))).collect();
    meta.insert("params".into(), Value::Object(params));
    meta.insert("query".into(), json!(uri.query().unwrap_or_default()));
    if let Some(auth) = auth {
        meta.insert("auth".into(), auth);
    }
    meta
}

/// `meta.auth` with the connection's client certificate as `client` (it
/// replaces a claim of that name): alone when there are no claims.
fn with_client(auth: Option<Value>, client: Option<&ClientCert>) -> Option<Value> {
    let Some(client) = client else {
        return auth;
    };
    let mut auth = auth.unwrap_or_else(|| json!({}));
    if let Some(claims) = auth.as_object_mut() {
        claims.insert("client".into(), client.0.as_ref().clone());
    }
    Some(auth)
}

/// `Server-Timing` with the trace id of the current request span.
fn add_timing(response: &mut Response, timing: &dispatch::Timing) {
    let trace = crate::telemetry::trace_id(&tracing::Span::current());
    if let Some(value) = crate::timing::server_timing(timing, trace.as_deref()) {
        response
            .headers_mut()
            .insert(header::HeaderName::from_static("server-timing"), value);
    }
}

/// Manual execution of any pipeline; waits for the whole pipeline. Traced
/// like an entrypoint (the caller's `traceparent` continues) and timed;
/// `?trace=steps` answers every step with the result (`crate::traced_run`).
pub(crate) async fn run(
    State(rt): State<Arc<Runtime>>,
    Path(pipeline): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let steps = match crate::step_trace::wanted(uri.query()) {
        Ok(steps) => steps,
        Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    let span = info_span!("run", pipeline = %pipeline);
    crate::telemetry::continue_trace(&span, &headers);
    let entry = (uri.query().unwrap_or_default().split('&')).find_map(|p| p.strip_prefix("path="));
    if let (true, Some(path)) = (steps, entry) {
        return crate::traced_run::run_as_entry(&rt, path, &body)
            .instrument(span)
            .await;
    }
    run_traced(rt, pipeline, body, steps).instrument(span).await
}

async fn run_traced(rt: Arc<Runtime>, pipeline: String, body: Bytes, steps: bool) -> Response {
    let Some(plan) = rt.current().and_then(|r| r.pipeline(&pipeline)) else {
        return error(StatusCode::NOT_FOUND, "unknown pipeline");
    };
    let payload = if body.is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_slice(&body)
    };
    let Ok(payload) = payload else {
        return error(StatusCode::BAD_REQUEST, "body is not JSON");
    };
    let event = Event {
        payload,
        meta: Map::new(),
    };
    if steps {
        return crate::traced_run::run(&rt, &pipeline, plan, event).await;
    }
    // Manual runs are for operators: always timed.
    let (result, timing) = dispatch::execute_timed(&rt, plan, event, Mode::Await).await;
    let mut response = respond(result);
    add_timing(&mut response, &timing);
    response
}

/// The caller's claims; `Err` means 401. The reason is only logged.
async fn authorize(route: &Route, headers: &HeaderMap) -> Result<Option<Value>, ()> {
    let Some(authorizer) = &route.authorizer else {
        return Ok(None);
    };
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    match authorizer.authorize(value).await {
        Ok(claims) => Ok(Some(claims)),
        Err(reason) => {
            tracing::info!(entrypoint = %route.entrypoint, %reason, "request refused");
            Err(())
        }
    }
}

/// Simulates `pipeline` of the active bundle; body `{payload, meta}`;
/// `?trace=steps` adds every step (`crate::step_trace`).
pub(crate) async fn simulate(
    State(rt): State<Arc<Runtime>>,
    Path(pipeline): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let steps = match crate::step_trace::wanted(uri.query()) {
        Ok(steps) => steps,
        Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    let input = if body.is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_slice(&body)
    };
    let Ok(input) = input else {
        return error(StatusCode::BAD_REQUEST, "body is not JSON");
    };
    if let Err(e) = crate::simulate::check_input(&input) {
        return error(StatusCode::BAD_REQUEST, &e);
    }
    let Some(dir) = rt.bundle_dir() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "no active release");
    };
    match rt.simulate_one(&dir, &pipeline, &input, steps).await {
        Ok(result) => axum::Json(result).into_response(),
        Err(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            axum::Json(json!({"error": format!("{e:#}")})),
        )
            .into_response(),
    }
}
