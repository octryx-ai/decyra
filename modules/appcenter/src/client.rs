//! HTTP to the runtime port: a short-lived token by `client_credentials`
//! (HTTP Basic), then a snapshot with a conditional GET.

use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use serde::Deserialize;
use tokio::sync::Mutex;

pub(crate) struct Client {
    http: reqwest::Client,
    url: String,
    id: String,
    secret: String,
    token: Mutex<Option<(String, Instant)>>,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
}

/// A snapshot body with its validator, or `None` when it did not change.
pub(crate) type Fetched = Option<(Vec<u8>, Option<String>)>;

impl Client {
    pub fn new(url: &str, id: &str, secret: &str, timeout: Duration) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            url: url.trim_end_matches('/').to_owned(),
            id: id.to_owned(),
            secret: secret.to_owned(),
            token: Mutex::new(None),
        })
    }

    /// The cached token, renewed 30 s before it expires.
    async fn token(&self) -> Result<String, String> {
        let mut cached = self.token.lock().await;
        if let Some((token, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let response = self
            .http
            .post(format!("{}/api/auth/runtime-service/token", self.url))
            .basic_auth(&self.id, Some(&self.secret))
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body("grant_type=client_credentials")
            .send()
            .await
            .map_err(|e| format!("token: {e}"))?;
        if !response.status().is_success() {
            return Err(format!("token: HTTP {}", response.status()));
        }
        let body = response.bytes().await.map_err(|e| format!("token: {e}"))?;
        let token: Token = serde_json::from_slice(&body).map_err(|e| format!("token: {e}"))?;
        let lifetime = Duration::from_secs(token.expires_in.saturating_sub(30));
        *cached = Some((token.access_token.clone(), Instant::now() + lifetime));
        Ok(token.access_token)
    }

    /// The snapshot at `path` unless it still matches `etag`. A rejected
    /// token is dropped and fetched again once.
    pub async fn snapshot(&self, path: &str, etag: Option<&str>) -> Result<Fetched, String> {
        for attempt in 0..2 {
            let mut request = self
                .http
                .get(format!("{}{path}", self.url))
                .header(AUTHORIZATION, format!("Bearer {}", self.token().await?));
            if let Some(etag) = etag {
                request = request.header(IF_NONE_MATCH, etag);
            }
            let response = request.send().await.map_err(|e| format!("snapshot: {e}"))?;
            match response.status() {
                StatusCode::NOT_MODIFIED => return Ok(None),
                StatusCode::UNAUTHORIZED if attempt == 0 => *self.token.lock().await = None,
                status if status.is_success() => {
                    let etag = response
                        .headers()
                        .get(ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    let body = response
                        .bytes()
                        .await
                        .map_err(|e| format!("snapshot: {e}"))?;
                    return Ok(Some((body.to_vec(), etag)));
                }
                status => return Err(format!("snapshot: HTTP {status}")),
            }
        }
        Err("snapshot: the token was refused twice".into())
    }
}

/// A short code for a failed call: `http_<status>`, `timeout` or `error`.
pub(crate) fn code(error: &str) -> String {
    if let Some(status) = error.split("HTTP ").nth(1) {
        let digits: String = status.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            return format!("http_{digits}");
        }
    }
    if error.contains("timed out") {
        "timeout".into()
    } else {
        "error".into()
    }
}
