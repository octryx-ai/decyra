//! Node `http_call`: one request to an `endpoint` datasource; puts out
//! `{status, body}`. The body goes as JSON (`body`) or as text, unchanged
//! (`bodyText`, e.g. a SOAP envelope).

use std::collections::BTreeMap;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::Value;

use crate::endpoint::{Call, Endpoint, Payload, check_path, header_name};

pub(crate) struct HttpCallType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CallConfig {
    /// The store of type `endpoint` (its `baseUrl`, headers and authentication).
    datasource_ref: String,
    /// The HTTP method: `get`, `post`, `put`, `patch` or `delete`.
    method: Verb,
    /// Below the datasource's `baseUrl`, e.g. `/customers/${event.id}`.
    #[serde(default)]
    path: String,
    /// Query parameters; `null` values are left out.
    #[serde(default)]
    query: BTreeMap<String, Value>,
    /// Sent as JSON.
    body: Option<Value>,
    /// Sent as is; the template must give a text (e.g. `${envelope.xml}`).
    /// The type comes from a `Content-Type` in `headers`, else
    /// `text/plain; charset=utf-8`.
    body_text: Option<Value>,
    /// Request headers; the datasource's headers win over these.
    #[serde(default)]
    headers: BTreeMap<String, Value>,
    /// Accepted status codes; any 2xx when empty.
    #[serde(default)]
    expect: Vec<u16>,
    /// The largest response body accepted (default 1 MiB, at most 256 MiB).
    max_bytes: Option<usize>,
    /// GET, PUT and DELETE only: tries again after a transport error, 429
    /// or 5xx, waiting 200 ms, 400 ms, … within the node's deadline.
    #[serde(default)]
    retries: u8,
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
enum Verb {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Verb {
    fn method(self) -> Method {
        match self {
            Self::Get => Method::GET,
            Self::Post => Method::POST,
            Self::Put => Method::PUT,
            Self::Patch => Method::PATCH,
            Self::Delete => Method::DELETE,
        }
    }
}

enum Body {
    Json(Template),
    Text(Template),
}

impl Body {
    fn compile(
        json: Option<Value>,
        text: Option<Value>,
        cx: &mut CompileCx<'_>,
    ) -> Result<Option<Self>, String> {
        Ok(match (json, text) {
            (Some(_), Some(_)) => return Err("give either body or bodyText".into()),
            (Some(json), None) => Some(Self::Json(cx.template(&json)?)),
            (None, Some(text)) => Some(Self::Text(cx.template(&text)?)),
            (None, None) => None,
        })
    }

    fn payload(&self, ev: &mut Eval<'_>) -> Result<Payload, String> {
        match self {
            Self::Json(template) => Ok(Payload {
                bytes: ev.template(template)?.to_string().into_bytes(),
                content_type: "application/json",
            }),
            Self::Text(template) => match ev.template(template)? {
                Value::String(text) => Ok(Payload {
                    bytes: text.into_bytes(),
                    content_type: "text/plain; charset=utf-8",
                }),
                _ => Err("bodyText must be a text".into()),
            },
        }
    }
}

struct HttpCall {
    endpoint: Arc<Endpoint>,
    method: Method,
    path: Template,
    query: Vec<(String, Template)>,
    headers: Vec<(HeaderName, Template)>,
    body: Option<Body>,
    expect: Vec<u16>,
    max_bytes: usize,
    retries: u8,
}

impl NodeType for HttpCallType {
    fn kind(&self) -> &'static str {
        "http_call"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<CallConfig>()
    }

    // `simulatable` stays false: it sees no config, so a GET cannot be told
    // apart from a call that changes something.

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![
            Variable::new("status", "integer"),
            Variable::new("body", "any"),
        ]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: CallConfig = parse_config(config)?;
        check_path(&config.path)?;
        if let Some(code) = config.expect.iter().find(|c| !(100..=599).contains(*c)) {
            return Err(format!("expect: {code} is not an HTTP status"));
        }
        let max_bytes = config.max_bytes.unwrap_or(crate::reply::MAX_BODY);
        if !(1..=crate::reply::MAX_BODY_LIMIT).contains(&max_bytes) {
            return Err("maxBytes: between 1 and 268435456 (256 MiB)".into());
        }
        let idempotent = matches!(config.method, Verb::Get | Verb::Put | Verb::Delete);
        if config.retries > 5 || (config.retries > 0 && !idempotent) {
            return Err("retries: at most 5, and only for GET, PUT or DELETE".into());
        }
        let endpoint = cx
            .connection(&config.datasource_ref)?
            .native::<Endpoint>()
            .ok_or_else(|| format!("datasource '{}' is not an endpoint", config.datasource_ref))?;
        let mut query = Vec::new();
        for (name, value) in config.query {
            query.push((name, cx.template(&value)?));
        }
        let mut headers = Vec::new();
        for (name, value) in &config.headers {
            headers.push((header_name(name)?, cx.template(value)?));
        }
        let body = Body::compile(config.body, config.body_text, cx)?;
        Ok(Box::new(HttpCall {
            endpoint,
            method: config.method.method(),
            path: cx.template(&Value::String(config.path))?,
            query,
            headers,
            body,
            expect: config.expect,
            max_bytes,
            retries: config.retries,
        }))
    }
}

#[async_trait]
impl Node for HttpCall {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let mut attempt = 0;
        let reply = loop {
            let sent = self.endpoint.send(self.call(ev)?, ev.deadline).await;
            let again = match &sent {
                Ok(reply) => reply.status.as_u16() == 429 || reply.status.is_server_error(),
                Err(_) => true,
            };
            let wait = std::time::Duration::from_millis(200 << attempt);
            if !again || attempt >= self.retries || std::time::Instant::now() + wait >= ev.deadline
            {
                break sent?;
            }
            tokio::time::sleep(wait).await;
            attempt += 1;
        };
        let status = reply.status;
        let expected = if self.expect.is_empty() {
            status.is_success()
        } else {
            self.expect.contains(&status.as_u16())
        };
        if !expected {
            ev.fail_status(status.as_u16());
            return Err(reply.refusal());
        }
        reply.output()
    }
}

impl HttpCall {
    /// The request with every template evaluated.
    fn call(&self, ev: &mut Eval<'_>) -> Result<Call, String> {
        let path = scalar(ev.template(&self.path)?, "path")?.unwrap_or_default();
        let mut query = Vec::new();
        for (name, template) in &self.query {
            if let Some(value) = scalar(ev.template(template)?, name)? {
                query.push((name.clone(), value));
            }
        }
        let mut headers = HeaderMap::new();
        for (name, template) in &self.headers {
            if let Some(value) = scalar(ev.template(template)?, name.as_str())? {
                let value = HeaderValue::from_str(&value)
                    .map_err(|_| format!("header '{name}': invalid value"))?;
                headers.insert(name.clone(), value);
            }
        }
        let body = match &self.body {
            Some(body) => Some(body.payload(ev)?),
            None => None,
        };
        Ok(Call {
            method: self.method.clone(),
            path,
            query,
            headers,
            body,
            max_bytes: self.max_bytes,
        })
    }
}

/// A query, header or path value as text; `null` means none.
fn scalar(value: Value, what: &str) -> Result<Option<String>, String> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        Value::Number(_) | Value::Bool(_) => Ok(Some(value.to_string())),
        Value::Array(_) | Value::Object(_) => {
            Err(format!("{what} must be text, a number or a boolean"))
        }
    }
}
