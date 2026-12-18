//! `POST /test`: the block tests and saved cases of a draft, or only those
//! of one `stream`, `suite` or `block` (a name the draft lacks: 400
//! `workbench.test.unknown`), with the time each took.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;

use super::draft::Draft;
use super::{Bench, coded, problem, with_draft};
use crate::test_select::{Filter, Unknown};

/// A draft and, optionally, the one stream, suite or block to test.
#[derive(Deserialize)]
pub(super) struct TestRequest {
    #[serde(flatten)]
    draft: Draft,
    stream: Option<String>,
    suite: Option<String>,
    block: Option<String>,
}

pub(super) async fn test(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(request): Json<TestRequest>,
) -> Response {
    let filters = [
        request.stream.map(Filter::Stream),
        request.suite.map(Filter::Suite),
        request.block.map(Filter::Block),
    ];
    let mut filters = filters.into_iter().flatten();
    let filter = filters.next();
    if filters.next().is_some() {
        let message = "at most one of stream, suite and block";
        let error = coded::Coded::new("workbench.test.filter", json!({}), message);
        return problem(StatusCode::BAD_REQUEST, &anyhow::Error::new(error));
    }
    let rt = bench.rt.clone();
    with_draft(&bench, &headers, &request.draft, |loaded| async move {
        match rt.run_tests(loaded.dir(), filter.as_ref()).await {
            Ok(mut report) => {
                loaded.place_cases(&mut report);
                Ok(report.json())
            }
            Err(error) => match error.downcast_ref::<Unknown>() {
                Some(Unknown(filter)) => {
                    let params = json!({"kind": filter.kind(), "name": filter.name()});
                    let message = error.to_string();
                    let coded = coded::Coded::new("workbench.test.unknown", params, message);
                    Err(anyhow::Error::new(coded::BadRequest(coded)))
                }
                None => Err(error),
            },
        }
    })
    .await
}
