//! A response read up to a size bound and decoded: JSON when it says so,
//! else text.

use reqwest::header::CONTENT_TYPE;
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};

use crate::endpoint::describe;

/// Larger bodies are refused, not cut (`maxBytes` of the node, 1 MiB by default).
pub(crate) const MAX_BODY: usize = 1 << 20;
/// The most a node may allow.
pub(crate) const MAX_BODY_LIMIT: usize = 256 << 20;
/// How much of an unexpected reply an error shows.
const SNIPPET: usize = 200;

pub(crate) struct Reply {
    pub status: StatusCode,
    json: bool,
    body: Vec<u8>,
}

impl Reply {
    pub async fn read(mut response: Response, max: usize) -> Result<Self, String> {
        let status = response.status();
        let too_large =
            || format!("HTTP {status}: response body larger than {max} bytes (maxBytes)");
        if response
            .content_length()
            .is_some_and(|length| length > max as u64)
        {
            return Err(too_large());
        }
        let json = is_json(&response);
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(describe)? {
            if body.len() + chunk.len() > max {
                return Err(too_large());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Self { status, json, body })
    }

    /// `{status, body}`; an empty body is `null`.
    pub fn output(self) -> Result<Value, String> {
        let body = if self.body.is_empty() {
            Value::Null
        } else if self.json {
            serde_json::from_slice(&self.body)
                .map_err(|e| format!("HTTP {}: body is not valid JSON: {e}", self.status))?
        } else {
            Value::String(String::from_utf8_lossy(&self.body).into_owned())
        };
        Ok(json!({"status": self.status.as_u16(), "body": body}))
    }

    /// Why an unexpected status fails the node: the status and the start
    /// of the body, never all of it.
    pub fn refusal(&self) -> String {
        let text = String::from_utf8_lossy(&self.body);
        let start: String = text.chars().take(SNIPPET).collect();
        format!("unexpected HTTP {}: {start}", self.status)
    }
}

/// `application/json` or a `+json` type.
fn is_json(response: &Response) -> bool {
    let media = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|media| media.trim().to_ascii_lowercase());
    media.is_some_and(|media| media == "application/json" || media.ends_with("+json"))
}
