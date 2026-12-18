//! Caller authentication for HTTP entrypoints: JWTs checked against a JWKS,
//! or a static bearer token given as a secret reference.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_sdk::{Authorizer, async_trait};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::RwLock;

/// `auth` of an http entrypoint. Secrets never live in the bundle.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub enum AuthConfig {
    Jwt(JwtConfig),
    Bearer(BearerConfig),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct JwtConfig {
    jwks_url: String,
    issuer: String,
    audience: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BearerConfig {
    /// The expected token; give it as `${secret:<name>}`, never in clear.
    token: String,
}

pub fn authorizer(config: AuthConfig) -> Result<Arc<dyn Authorizer>, String> {
    Ok(match config {
        AuthConfig::Jwt(jwt) => Arc::new(Jwt::new(jwt)),
        AuthConfig::Bearer(bearer) => {
            if bearer.token.trim().is_empty() {
                return Err("bearer token is empty".into());
            }
            Arc::new(Bearer(bearer.token))
        }
    })
}

fn bearer_token(authorization: Option<&str>) -> Result<&str, String> {
    authorization
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| "missing bearer token".to_owned())
}

struct Bearer(String);

#[async_trait]
impl Authorizer for Bearer {
    async fn authorize(&self, authorization: Option<&str>) -> Result<Value, String> {
        let given = bearer_token(authorization)?.as_bytes();
        let expected = self.0.as_bytes();
        // Constant time for equal lengths; the length itself is not secret.
        let same = given.len() == expected.len()
            && given
                .iter()
                .zip(expected)
                .fold(0, |acc, (a, b)| acc | (a ^ b))
                == 0;
        if same {
            Ok(json!({ "method": "bearer" }))
        } else {
            Err("wrong bearer token".into())
        }
    }
}

/// Refetched at most this often, also when an unknown key id shows up.
const JWKS_REFRESH: Duration = Duration::from_secs(60);

struct Jwt {
    config: JwtConfig,
    http: reqwest::Client,
    keys: RwLock<Option<(JwkSet, Instant)>>,
}

impl Jwt {
    fn new(config: JwtConfig) -> Self {
        // A slow identity provider must not hold requests forever.
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        Self {
            config,
            http,
            keys: RwLock::new(None),
        }
    }

    /// The key for `kid`, refreshing the JWKS when it is unknown and the cache is old enough.
    async fn key(&self, kid: &str) -> Result<DecodingKey, String> {
        if let Some((set, _)) = &*self.keys.read().await
            && let Some(jwk) = set.find(kid)
        {
            return DecodingKey::from_jwk(jwk).map_err(|e| e.to_string());
        }
        let mut keys = self.keys.write().await;
        let stale = keys
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() >= JWKS_REFRESH);
        if stale {
            let set: JwkSet = self
                .http
                .get(&self.config.jwks_url)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            *keys = Some((set, Instant::now()));
        }
        let jwk = keys
            .as_ref()
            .and_then(|(set, _)| set.find(kid))
            .ok_or("unknown key id")?;
        DecodingKey::from_jwk(jwk).map_err(|e| e.to_string())
    }
}

#[async_trait]
impl Authorizer for Jwt {
    async fn authorize(&self, authorization: Option<&str>) -> Result<Value, String> {
        let token = bearer_token(authorization)?;
        let header = decode_header(token).map_err(|e| e.to_string())?;
        let kid = header.kid.ok_or("token has no key id")?;
        let key = self.key(&kid).await?;
        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[&self.config.issuer]);
        validation.set_audience(&[&self.config.audience]);
        let data = decode::<Value>(token, &key, &validation).map_err(|e| e.to_string())?;
        Ok(data.claims)
    }
}
