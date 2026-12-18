//! HTTP to the authoring system's runtime port: a short-lived token by
//! `client_credentials` (HTTP Basic), then GET/POST with it.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

pub(crate) struct Client {
    http: reqwest::Client,
    base: String,
    /// Largest download (`DECYRA_MAX_RELEASE_BYTES`).
    max_bytes: u64,
    id: String,
    secret: String,
    token: Mutex<Option<(String, Instant)>>,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
}

impl Client {
    /// A client of the runtime port at `url` as runtime client `id`,
    /// downloading at most `max_bytes` per object.
    pub fn new(url: &str, id: &str, secret: &str, max_bytes: u64) -> Result<Self> {
        check_url(url)?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            base: url.trim_end_matches('/').to_owned(),
            max_bytes,
            id: id.to_owned(),
            secret: secret.to_owned(),
            token: Mutex::new(None),
        })
    }

    async fn token(&self) -> Result<String> {
        let mut cached = self.token.lock().await;
        if let Some((token, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let url = format!("{}/api/auth/runtime-service/token", self.base);
        let request = self
            .http
            .post(&url)
            .basic_auth(&self.id, Some(&self.secret));
        let response = request
            .form(&[("grant_type", "client_credentials")])
            .send()
            .await?;
        let token: Token = response.error_for_status()?.json().await.context("token")?;
        let lifetime = Duration::from_secs(token.expires_in.saturating_sub(30));
        *cached = Some((token.access_token.clone(), Instant::now() + lifetime));
        Ok(token.access_token)
    }

    /// JSON at `path` unless it still matches `etag`; with its new `ETag`.
    pub async fn json(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Option<(Value, Option<String>)>> {
        let mut request = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(self.token().await?);
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("GET {path}"))?;
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let value = response.error_for_status()?.json().await?;
        Ok(Some((value, etag)))
    }

    pub async fn bytes(&self, path: &str) -> Result<Vec<u8>> {
        if !path.starts_with('/') || path.contains("://") {
            bail!("path '{path}' must be a path on the same server");
        }
        let request = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(self.token().await?);
        let response = request
            .send()
            .await
            .with_context(|| format!("GET {path}"))?;
        let mut response = response.error_for_status()?;
        let max = self.max_bytes;
        let too_large =
            || anyhow::anyhow!("GET {path}: larger than {max} bytes (DECYRA_MAX_RELEASE_BYTES)");
        if response.content_length().is_some_and(|n| n > max) {
            return Err(too_large());
        }
        // Counted as it arrives: the header may be absent or lie.
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if (bytes.len() + chunk.len()) as u64 > max {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<()> {
        let request = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(self.token().await?);
        request.json(body).send().await?.error_for_status()?;
        Ok(())
    }
}

/// The runtime port's base URL: `https`, or `http` only to this machine
/// (a local authoring system or a sidecar), since tokens and releases
/// travel over it.
///
/// # Errors
/// Not a URL, another scheme, or `http` to another host.
pub fn check_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).with_context(|| format!("DECYRA_PULL_URL '{url}'"))?;
    let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if local => Ok(()),
        _ => bail!("DECYRA_PULL_URL '{url}': https, or http only to localhost"),
    }
}
