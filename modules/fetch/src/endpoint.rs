//! An HTTP API below a fixed base URL: builds, signs and sends one call
//! within its time budget.

use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_TYPE, HOST, HeaderMap, HeaderName};
use reqwest::{Method, Url};

use crate::reply::Reply;
use crate::sigv4::Signer;
use crate::token::Tokens;

pub(crate) struct Endpoint {
    http: reqwest::Client,
    base: Url,
    timeout: Duration,
    /// Static headers (auth included); they win over a node's headers.
    headers: HeaderMap,
    signer: Option<Signer>,
    /// `client_credentials`: a token per call, renewed after a 401.
    tokens: Option<Tokens>,
    /// The datasource's name (labels of its series).
    datasource: String,
}

/// One request of a node, its templates evaluated.
#[derive(Clone)]
pub(crate) struct Call {
    pub method: Method,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: HeaderMap,
    pub body: Option<Payload>,
    /// The largest response body accepted.
    pub max_bytes: usize,
}

/// A request body and the content type it goes with unless a header names one.
#[derive(Clone)]
pub(crate) struct Payload {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

impl Endpoint {
    pub fn new(
        base: &str,
        timeout: Duration,
        headers: HeaderMap,
        signer: Option<Signer>,
    ) -> Result<Self, String> {
        let base = Url::parse(base).map_err(|e| format!("baseUrl: {e}"))?;
        let plain = base.username().is_empty()
            && base.password().is_none()
            && base.query().is_none()
            && base.fragment().is_none();
        if !matches!(base.scheme(), "http" | "https") || !base.has_host() || !plain {
            return Err(
                "baseUrl: http(s)://host[:port][/path], no credentials, query or fragment".into(),
            );
        }
        let http = reqwest::Client::builder()
            // A redirect could lead to another host.
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(CachedDns)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            base,
            timeout,
            headers,
            signer,
            tokens: None,
            datasource: String::new(),
        })
    }

    /// The same endpoint, authenticated by `client_credentials` tokens.
    #[must_use]
    pub fn with_tokens(mut self, tokens: Tokens) -> Self {
        self.tokens = Some(tokens);
        self
    }

    /// The same endpoint, its calls labelled with datasource `name`.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        name.clone_into(&mut self.datasource);
        self
    }

    /// Sends `call` and reads the reply before `deadline` and within the
    /// datasource timeout, whichever ends first. Timed by method; a failed
    /// call or a server error (5xx) counts with its code. A call cut off
    /// there ends in the background, so its connection stays pooled.
    /// With `client_credentials`, a 401 drops the token and the call is sent
    /// once more with a new one (an expired or revoked token).
    pub async fn send(&self, call: Call, deadline: Instant) -> Result<Reply, String> {
        let Some(tokens) = &self.tokens else {
            return self.send_once(call, deadline).await;
        };
        let again = call.clone();
        let reply = self.send_once(call, deadline).await;
        if reply
            .as_ref()
            .is_ok_and(|r| r.status == reqwest::StatusCode::UNAUTHORIZED)
        {
            tokens.forget().await;
            return self.send_once(again, deadline).await;
        }
        reply
    }

    async fn send_once(&self, call: Call, deadline: Instant) -> Result<Reply, String> {
        let started = Instant::now();
        let budget = started + self.timeout;
        let until = deadline.min(budget);
        let operation = call.method.as_str().to_owned();
        let max = call.max_bytes;
        let result = match tokio::time::timeout_at(until.into(), self.request(call)).await {
            Err(_) => None,
            Ok(Err(error)) => Some(Err(error)),
            Ok(Ok(request)) => {
                let http = self.http.clone();
                let exchange = async move {
                    let response = http.execute(request).await.map_err(describe)?;
                    Reply::read(response, max).await
                };
                decyra_sdk::late::finish(&self.datasource, &operation, until, exchange).await
            }
        };
        let code = match &result {
            None => Some("timeout".to_owned()),
            Some(Err(_)) => Some("error".to_owned()),
            Some(Ok(reply)) if reply.status.is_server_error() => {
                Some(format!("http_{}", reply.status.as_u16()))
            }
            Some(Ok(_)) => None,
        };
        decyra_sdk::ops::record_call(&self.datasource, &operation, started, code.as_deref());
        match result {
            Some(reply) => reply,
            None if deadline < budget => Err("node deadline exceeded".into()),
            None => Err(format!("no reply within {} ms", self.timeout.as_millis())),
        }
    }

    /// The request of `call`, signed when the datasource signs.
    async fn request(&self, call: Call) -> Result<reqwest::Request, String> {
        let url = self.url(&call.path, &call.query)?;
        let typed =
            call.headers.contains_key(CONTENT_TYPE) || self.headers.contains_key(CONTENT_TYPE);
        let mut builder = self
            .http
            .request(call.method, url)
            .headers(call.headers)
            .headers(self.headers.clone());
        if let Some(body) = call.body {
            if !typed {
                builder = builder.header(CONTENT_TYPE, body.content_type);
            }
            builder = builder.body(body.bytes);
        }
        let mut request = builder.build().map_err(describe)?;
        if let Some(tokens) = &self.tokens {
            let value = tokens.authorization().await?;
            request
                .headers_mut()
                .insert(reqwest::header::AUTHORIZATION, value);
        }
        if let Some(signer) = &self.signer {
            signer.sign(&mut request).await?;
        }
        Ok(request)
    }

    /// `path` below the base, with `query`. Errors do not repeat the path:
    /// it is built from event data.
    fn url(&self, path: &str, query: &[(String, String)]) -> Result<Url, String> {
        check_path(path)?;
        let mut url = if path.is_empty() {
            self.base.clone()
        } else {
            let base = self.base.as_str().trim_end_matches('/');
            Url::parse(&format!("{base}/{}", path.trim_start_matches('/')))
                .map_err(|_| "path does not form a valid URL")?
        };
        if !self.contains(&url) {
            return Err("path must stay below baseUrl".into());
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    /// Same origin as the base, and its path or one below it.
    fn contains(&self, url: &Url) -> bool {
        let prefix = self.base.path().trim_end_matches('/');
        let below = url
            .path()
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'));
        url.origin() == self.base.origin() && (below || url.path() == self.base.path())
    }
}

/// Refuses paths that would name a host: `://` or a leading `//`.
pub(crate) fn check_path(path: &str) -> Result<(), String> {
    if path.contains("://") || path.starts_with("//") {
        return Err("path must be relative to baseUrl (no '://', no leading '//')".into());
    }
    Ok(())
}

/// A header name a config may set; `Host` would select another site.
pub(crate) fn header_name(name: &str) -> Result<HeaderName, String> {
    let header = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| format!("header '{name}': invalid name"))?;
    if header == HOST {
        return Err("header 'Host' cannot be set".into());
    }
    Ok(header)
}

/// A transport error with its causes, without the URL (its query may
/// carry event data).
pub(crate) fn describe(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(inner) = cause {
        text = format!("{text}: {inner}");
        cause = inner.source();
    }
    text
}

/// Names through the process cache (`decyra_sdk::dns`).
struct CachedDns;

impl reqwest::dns::Resolve for CachedDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let found = decyra_sdk::dns::resolve_port(&name, 0).await?;
            let addresses: reqwest::dns::Addrs = Box::new(found.into_iter());
            Ok(addresses)
        })
    }
}
