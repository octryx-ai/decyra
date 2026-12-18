//! The W3C `Server-Timing` header of an answer: the time until the response
//! (`total`), each node that ran before it, and the trace id that links the
//! answer to its trace (traceability per request).

use std::time::Duration;

use axum::http::HeaderValue;

use crate::dispatch::Timing;

/// `total;dur=…, <node>;dur=…, trace;desc="<id>"`, durations in ms.
pub fn server_timing(timing: &Timing, trace_id: Option<&str>) -> Option<HeaderValue> {
    let mut parts = vec![metric("total", timing.total)];
    parts.extend(timing.nodes.iter().map(|(node, took)| metric(node, *took)));
    if let Some(id) = trace_id {
        parts.push(format!("trace;desc=\"{}\"", token(id)));
    }
    HeaderValue::from_str(&parts.join(", ")).ok()
}

fn metric(name: &str, took: Duration) -> String {
    format!("{};dur={:.3}", token(name), took.as_secs_f64() * 1000.0)
}

/// A header token: characters outside RFC 9110 `tchar` become `_`.
fn token(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}
