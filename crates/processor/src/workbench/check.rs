//! `POST /check`: every problem of a draft, and the warnings of one in the
//! project form (`unused-library-entry`, `profile-time-unit`), which never
//! fail the check.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::draft::Draft;
use super::{Bench, Problems, answer, problems, with_draft_then};

pub(super) async fn check(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(draft): Json<Draft>,
) -> Response {
    let rt = bench.rt.clone();
    let work = |loaded: Arc<super::Loaded>| async move {
        let problems = loaded.check(&rt).await?;
        if problems.is_empty() {
            Ok(json!({"problems": []}))
        } else {
            Err(anyhow::Error::new(Problems(problems)))
        }
    };
    with_draft_then(&bench, &headers, &draft, work, |loaded, outcome| {
        let warnings = loaded.warnings();
        match outcome {
            Ok(mut value) => {
                value["warnings"] = json!(warnings);
                Json(value).into_response()
            }
            Err(error) if error.is::<Problems>() => {
                let found = problems(&loaded.located(error));
                let body = json!({"problems": found, "warnings": warnings});
                (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response()
            }
            Err(error) => answer(loaded, Err(error)),
        }
    })
    .await
}
