//! OAuth 2.0 `client_credentials` (RFC 6749 4.4) for an endpoint: a
//! short-lived token from the token URL, the client authenticated by HTTP
//! Basic, kept until 30 s before it expires and dropped when the API answers
//! 401. Neither secret nor token appears in errors or logs.

use std::time::{Duration, Instant};

use reqwest::Url;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::endpoint::describe;

/// The largest token answer read.
const MAX_ANSWER: usize = 64 << 10;
/// Renewed this long before the token expires.
const EARLY: u64 = 30;

pub(crate) struct Tokens {
    http: reqwest::Client,
    url: Url,
    client_id: String,
    client_secret: String,
    scope: Option<String>,
    cached: Mutex<Option<(HeaderValue, Instant)>>,
}

#[derive(Deserialize)]
struct Issued {
    access_token: String,
    token_type: Option<String>,
    expires_in: Option<u64>,
}

impl Tokens {
    pub fn new(
        token_url: &str,
        client_id: String,
        client_secret: String,
        scope: Option<String>,
    ) -> Result<Self, String> {
        let url = Url::parse(token_url).map_err(|e| format!("tokenUrl: {e}"))?;
        let plain = url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        if !matches!(url.scheme(), "http" | "https") || !url.has_host() || !plain {
            return Err(
                "tokenUrl: http(s)://host[:port]/path, no credentials, query or fragment".into(),
            );
        }
        if client_id.is_empty() || client_id.contains(':') || client_secret.is_empty() {
            return Err(
                "clientCredentials: clientId (without ':') and clientSecret are required".into(),
            );
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            url,
            client_id,
            client_secret,
            scope,
            cached: Mutex::new(None),
        })
    }

    /// The `Authorization` value: the cached token while it is fresh, else a new one.
    pub async fn authorization(&self) -> Result<HeaderValue, String> {
        let mut cached = self.cached.lock().await;
        if let Some((value, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(value.clone());
        }
        let (value, lifetime) = self.fetch().await?;
        *cached = (lifetime > 0).then(|| {
            (
                value.clone(),
                Instant::now() + Duration::from_secs(lifetime),
            )
        });
        Ok(value)
    }

    /// The API refused the token (401): the next call fetches a new one.
    pub async fn forget(&self) {
        *self.cached.lock().await = None;
    }

    async fn fetch(&self) -> Result<(HeaderValue, u64), String> {
        let mut response = self
            .http
            .post(self.url.clone())
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(self.form()?)
            .send()
            .await
            .map_err(|e| format!("token: {}", describe(e)))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("token: HTTP {status}"));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(describe)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err("token: answer too large".into());
            }
            body.extend_from_slice(&chunk);
        }
        bearer(&body)
    }

    /// The request body, `application/x-www-form-urlencoded` by the URL serializer.
    fn form(&self) -> Result<String, String> {
        let mut encoder = Url::parse("http://form.invalid/").map_err(|e| e.to_string())?;
        encoder
            .query_pairs_mut()
            .append_pair("grant_type", "client_credentials");
        if let Some(scope) = &self.scope {
            encoder.query_pairs_mut().append_pair("scope", scope);
        }
        Ok(encoder.query().unwrap_or_default().to_owned())
    }
}

/// The `Authorization` value of a token answer and how long to keep it.
fn bearer(answer: &[u8]) -> Result<(HeaderValue, u64), String> {
    let issued: Issued =
        serde_json::from_slice(answer).map_err(|_| "token: no access_token in the answer")?;
    if issued
        .token_type
        .as_deref()
        .is_some_and(|t| !t.eq_ignore_ascii_case("bearer"))
    {
        return Err("token: token_type is not Bearer".into());
    }
    let mut value = HeaderValue::from_str(&format!("Bearer {}", issued.access_token))
        .map_err(|_| "token: invalid characters in access_token")?;
    value.set_sensitive(true);
    // Without expires_in the token is used for this call only.
    Ok((value, issued.expires_in.unwrap_or(0).saturating_sub(EARLY)))
}
