//! Module `fetch`: datasource `endpoint` (an HTTP API below a fixed base URL,
//! with static headers and bearer, basic, OAuth 2.0 client credentials or AWS
//! Signature V4 auth) and node
//! `http_call`, which calls it and puts out `{status, body}`.
//!
//! SSRF guard: the host comes only from the datasource's `baseUrl`; a node
//! sets the path below it, never scheme, host or port. Paths with `://` or a
//! leading `//` are refused, the resolved URL (`..` applied) must keep the
//! base's origin and path prefix, redirects are not followed and no `Host`
//! header can be set.

mod endpoint;
mod node;
mod reply;
mod sigv4;
#[cfg(test)]
mod tests;
mod token;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::Value;

use crate::endpoint::{Endpoint, header_name};
use crate::sigv4::Signer;
use crate::token::Tokens;

decyra_sdk::register!("fetch", register);

fn register(registry: &mut Registry) {
    registry.datasource(EndpointType);
    registry.node(node::HttpCallType);
}

struct EndpointType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EndpointConfig {
    /// Every request goes below this URL, e.g. `https://api.example.com/v1`.
    base_url: String,
    /// Budget per request (at most 10 minutes); an earlier node deadline
    /// cuts it shorter.
    #[serde(default = "default_timeout")]
    timeout_millis: u64,
    /// Sent with every request, e.g. an API key given as `${secret:name}`.
    #[serde(default)]
    headers: BTreeMap<String, String>,
    /// How each request is authenticated: `bearer: <token>`, `basic: {user, password}`, `awsSigV4:
    /// {region, service}` or `clientCredentials: {tokenUrl, clientId, clientSecret, scope}`;
    /// secrets as `${secret:name}`.
    auth: Option<Auth>,
}

/// How requests prove who sends them.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
enum Auth {
    /// `Authorization: Bearer <token>`; give the token as `${secret:name}`.
    Bearer(String),
    /// HTTP Basic.
    Basic { user: String, password: String },
    /// AWS Signature V4, credentials from the default AWS chain.
    AwsSigV4 { region: String, service: String },
    /// OAuth 2.0 client credentials: a token from `tokenUrl` (client by HTTP
    /// Basic, secrets as `${secret:name}`), sent as Bearer, renewed 30 s
    /// before it expires and after a 401 (the call then goes once more).
    #[serde(rename_all = "camelCase")]
    ClientCredentials {
        token_url: String,
        client_id: String,
        client_secret: String,
        /// Sent as `scope` when given.
        scope: Option<String>,
    },
}

/// How each request is authenticated beyond the static headers.
enum PerRequest {
    None,
    Sign(Signer),
    Tokens(Tokens),
}

/// Upper bound of `timeoutMillis`, so a deadline can always be computed.
const MAX_TIMEOUT: u64 = 600_000;

fn default_timeout() -> u64 {
    2_000
}

/// The static headers; their values never appear in errors or logs.
fn static_headers(headers: &BTreeMap<String, String>) -> Result<HeaderMap, String> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let name = header_name(name)?;
        let mut value =
            HeaderValue::from_str(value).map_err(|_| format!("header '{name}': invalid value"))?;
        value.set_sensitive(true);
        map.insert(name, value);
    }
    Ok(map)
}

/// Puts bearer and basic credentials into the static headers; for AWS
/// Signature V4 a signer signs each request, for client credentials each
/// request gets the current token.
async fn authenticate(auth: Option<Auth>, headers: &mut HeaderMap) -> Result<PerRequest, String> {
    if auth.is_some() && headers.contains_key(AUTHORIZATION) {
        return Err("give either auth or an Authorization header".into());
    }
    let value = match auth {
        None => return Ok(PerRequest::None),
        Some(Auth::AwsSigV4 { region, service }) => {
            return Signer::from_chain(region, service)
                .await
                .map(PerRequest::Sign);
        }
        Some(Auth::ClientCredentials {
            token_url,
            client_id,
            client_secret,
            scope,
        }) => {
            return Tokens::new(&token_url, client_id, client_secret, scope)
                .map(PerRequest::Tokens);
        }
        Some(Auth::Bearer(token)) => format!("Bearer {token}"),
        Some(Auth::Basic { user, password }) => {
            format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
        }
    };
    let mut value = HeaderValue::from_str(&value).map_err(|_| "auth: invalid characters")?;
    value.set_sensitive(true);
    headers.insert(AUTHORIZATION, value);
    Ok(PerRequest::None)
}

#[async_trait]
impl DatasourceType for EndpointType {
    fn kind(&self) -> &'static str {
        "endpoint"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<EndpointConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: EndpointConfig = parse_config(config)?;
        if !(1..=MAX_TIMEOUT).contains(&config.timeout_millis) {
            return Err(format!("timeoutMillis: 1 to {MAX_TIMEOUT}"));
        }
        let mut headers = static_headers(&config.headers)?;
        let per_request = authenticate(config.auth, &mut headers).await?;
        let timeout = Duration::from_millis(config.timeout_millis);
        let (signer, tokens) = match per_request {
            PerRequest::None => (None, None),
            PerRequest::Sign(signer) => (Some(signer), None),
            PerRequest::Tokens(tokens) => (None, Some(tokens)),
        };
        let mut endpoint = Endpoint::new(&config.base_url, timeout, headers, signer)?;
        if let Some(tokens) = tokens {
            endpoint = endpoint.with_tokens(tokens);
        }
        let endpoint = endpoint.named(cx.datasource());
        Ok(Connection {
            native: vec![Arc::new(endpoint)],
            ..Connection::default()
        })
    }
}
