//! What an entrypoint answers for a body once the caller is authorized:
//! the body parsed and checked against the route's schema, the input
//! contract and the tenant applied, the pipeline run, and the fallback
//! answer where the entrypoint has one. Live requests (`crate::http`) and
//! entrypoint test cases (`crate::entry_case`) share it.

use std::future::Future;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use decyra_engine::{Event, Plan};
use decyra_sdk::RunResult;
use serde_json::{Map, Value, json};

use crate::answer::{answer, error, fall_back};
use crate::revision::Route;
use crate::traffic::Traffic;

/// Answers `body` with `meta`; `run` executes the selected plan. Fallback
/// answers are counted in `traffic` when given.
pub(crate) async fn serve<F, Fut>(
    route: &Route,
    meta: Map<String, Value>,
    body: &Bytes,
    traffic: Option<&Traffic>,
    run: F,
) -> Response
where
    F: FnOnce(Arc<Plan>, Event) -> Fut,
    Fut: Future<Output = RunResult>,
{
    let fallback = route.target.fallback.as_ref();
    let invalid = fallback.filter(|f| f.on_invalid_input);
    let count = |reason| {
        if let Some(traffic) = traffic {
            traffic.fell_back(&route.entrypoint, reason);
        }
    };
    let payload = match (parse(body, route), invalid) {
        (Ok(payload), _) => payload,
        (Err((reason, ..)), Some(fallback)) => {
            count(reason);
            return fall_back(fallback, &Value::Null, &meta);
        }
        (Err((_, status, body)), None) => return (status, axum::Json(body)).into_response(),
    };
    let mut event = Event { payload, meta };
    let plan = match (route.target.select(&mut event), invalid) {
        (Ok(plan), _) => plan,
        (Err(_), Some(fallback)) => {
            count("invalid_input");
            return fall_back(fallback, &event.payload, &event.meta);
        }
        (Err(reason), None) => return error(StatusCode::BAD_REQUEST, &reason),
    };
    // The fallback body may read the event: kept only when there is one.
    let arrived = fallback.map(|_| (event.payload.clone(), event.meta.clone()));
    let result = run(plan, event).await;
    if let (Some(reason), Some(_)) = (fallback_reason(&result), fallback) {
        count(reason);
    }
    answer(result, &route.target, arrived.as_ref())
}

/// The plan and event an entrypoint makes of `body` (input names, `set`,
/// contract), for a traced run of what the entrypoint would run.
pub(crate) fn event_of(
    route: &Route,
    meta: Map<String, Value>,
    body: &Bytes,
) -> Result<(Arc<Plan>, Event), String> {
    let payload = parse(body, route).map_err(|(reason, ..)| reason.to_owned())?;
    let mut event = Event { payload, meta };
    let plan = route.target.select(&mut event)?;
    Ok((plan, event))
}

/// Why a run ends in the fallback answer, if it does.
fn fallback_reason(result: &RunResult) -> Option<&'static str> {
    match result {
        RunResult::Timeout => Some("timeout"),
        RunResult::Failed { .. } => Some("failed"),
        RunResult::Busy => Some("busy"),
        RunResult::Completed(_) => None,
    }
}

/// Why a body is refused (`not_json`, `invalid_input`), status and answer.
type Refused = (&'static str, StatusCode, Value);

/// JSON body (empty means `null`), renamed (`names`, `set`) and checked
/// against the entrypoint schema.
fn parse(body: &Bytes, route: &Route) -> Result<Value, Refused> {
    let mut payload = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).map_err(|_| {
            let answer = json!({ "error": "body is not JSON" });
            ("not_json", StatusCode::BAD_REQUEST, answer)
        })?
    };
    route.target.rename(&mut payload).map_err(|error| {
        (
            "invalid_input",
            StatusCode::BAD_REQUEST,
            json!({ "error": error }),
        )
    })?;
    if let Some(schema) = &route.schema {
        let fields: Vec<String> = schema
            .iter_errors(&payload)
            .map(|e| e.instance_path().to_string())
            .collect();
        if !fields.is_empty() {
            let body = json!({ "error": "invalid input", "fields": fields });
            return Err(("invalid_input", StatusCode::BAD_REQUEST, body));
        }
    }
    Ok(payload)
}
