//! Module `http`: request/response entrypoints. The processor serves the
//! routes; this module validates the config, loads the input schema and
//! builds the caller authentication.

mod auth;

use decyra_sdk::{
    Config, HttpRoute, RESERVED_PREFIX, Registry, Trigger, TriggerCx, TriggerType, parse_config,
};
use serde::Deserialize;

decyra_sdk::register!("http", register);

fn register(registry: &mut Registry) {
    registry.trigger(HttpType);
}

struct HttpType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HttpConfig {
    method: Method,
    /// Path with `{param}` segments, e.g. `/entities/{id}`.
    path: String,
    /// Bundle-relative path of a JSON Schema the request body must satisfy.
    input_schema: Option<String>,
    /// Caller authentication; without it the entrypoint is public.
    auth: Option<auth::AuthConfig>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

struct HttpTrigger(HttpRoute);

impl TriggerType for HttpType {
    fn kind(&self) -> &'static str {
        "http"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<HttpConfig>()
    }

    fn prepare(&self, config: &Config, cx: &TriggerCx<'_>) -> Result<Box<dyn Trigger>, String> {
        let config: HttpConfig = parse_config(config)?;
        if !config.path.starts_with('/') || config.path.starts_with(RESERVED_PREFIX) {
            return Err(format!(
                "path '{}' must start with '/' and not with {RESERVED_PREFIX}",
                config.path
            ));
        }
        let input_schema = match &config.input_schema {
            Some(path) => {
                let text = cx.file(path)?;
                Some(decyra_sdk::data_file::parse(path, text).map_err(|e| format!("{path}: {e}"))?)
            }
            None => None,
        };
        Ok(Box::new(HttpTrigger(HttpRoute {
            method: config.method.as_str().to_owned(),
            path: config.path,
            input_schema,
            authorizer: config.auth.map(auth::authorizer).transpose()?,
        })))
    }
}

impl Trigger for HttpTrigger {
    fn route(&self) -> Option<HttpRoute> {
        Some(self.0.clone())
    }
}
