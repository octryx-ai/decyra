//! Node `reference_publish`, for jobs: writes new files next to the
//! datasource's pointer and then moves the pointer to them. Servers that
//! read the same pointer load them on their next refresh, without a
//! revision. A file is a JSON `document`, bytes as `body: {base64: …}`, or
//! a download `fromUrl` (absolute, or relative to the pointer) pinned by
//! `sha256`; `sha256` also checks the other two.

use std::collections::BTreeMap;
use std::sync::Arc;

use data_encoding::BASE64;
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use crate::data::Pointed;
use crate::fetch::verified;
use crate::pointer::Upload;

pub(crate) struct PublishType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PublishConfig {
    /// A `reference` datasource with a `pointer`.
    source: String,
    /// File name of the main document (a template), e.g. `rates-${…}.json`;
    /// without it the pointer keeps its main document.
    name: Option<Value>,
    /// The main document (a template).
    document: Option<Value>,
    /// The main document as bytes: `{base64: …}`.
    body: Option<BodyConfig>,
    /// A download as the main document (absolute, or relative to the pointer, a template); needs
    /// `sha256`.
    from_url: Option<Value>,
    /// The SHA-256 the main document's bytes must have (a template).
    sha256: Option<Value>,
    /// Further files the pointer names, by artifact name; artifacts not
    /// given stay as they were.
    #[serde(default)]
    artifacts: BTreeMap<String, FileConfig>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileConfig {
    /// File name (a template).
    name: Value,
    document: Option<Value>,
    /// The file as bytes: `{base64: …}`.
    body: Option<BodyConfig>,
    /// A URL to download (a template); needs `sha256`.
    from_url: Option<Value>,
    /// The SHA-256 the bytes must have (a template).
    sha256: Option<Value>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct BodyConfig {
    /// The bytes as standard base64 (a template).
    base64: Value,
}

enum Body {
    Document(Template),
    Base64(Template),
    Url(Template),
}

struct File {
    name: Template,
    body: Body,
    sha256: Option<Template>,
}

impl File {
    fn compile(config: FileConfig, cx: &mut CompileCx<'_>) -> Result<Self, String> {
        let pinned = config.sha256.is_some();
        let body = match (config.document, config.body, config.from_url) {
            (Some(document), None, None) => Body::Document(cx.template(&document)?),
            (None, Some(body), None) => Body::Base64(cx.template(&body.base64)?),
            (None, None, Some(url)) if pinned => Body::Url(cx.template(&url)?),
            (None, None, Some(_)) => return Err("fromUrl needs sha256".into()),
            _ => return Err("give one of document, body or fromUrl".into()),
        };
        let sha256 = config.sha256.map(|s| cx.template(&s)).transpose()?;
        Ok(Self {
            name: cx.template(&config.name)?,
            body,
            sha256,
        })
    }
}

struct Publish {
    target: Arc<Pointed>,
    main: Option<File>,
    artifacts: Vec<(String, File)>,
}

impl NodeType for PublishType {
    fn kind(&self) -> &'static str {
        "reference_publish"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<PublishConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![
            Variable::new("name", "text"),
            Variable::new("sha256", "text"),
            Variable::new("location", "text"),
            Variable::new("artifacts", "any"),
        ]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: PublishConfig = parse_config(config)?;
        let target = cx.connection(&config.source)?.native::<Pointed>();
        let target = target.ok_or_else(|| {
            let source = &config.source;
            format!("datasource '{source}' has no pointer to publish to")
        })?;
        let main = match (config.name, config.document, config.body, config.from_url) {
            (None, None, None, None) if config.sha256.is_none() => None,
            (Some(name), document, body, from_url) => {
                let file = FileConfig {
                    name,
                    document,
                    body,
                    from_url,
                    sha256: config.sha256,
                };
                Some(File::compile(file, cx)?)
            }
            _ => return Err("the main document needs a name".into()),
        };
        let mut artifacts = Vec::new();
        for (key, file) in config.artifacts {
            let file = File::compile(file, cx).map_err(|e| format!("artifacts.{key}: {e}"))?;
            artifacts.push((key, file));
        }
        if main.is_none() && artifacts.is_empty() {
            return Err("nothing to publish: give a document or artifacts".into());
        }
        Ok(Box::new(Publish {
            target,
            main,
            artifacts,
        }))
    }
}

#[async_trait]
impl Node for Publish {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let main = match &self.main {
            Some(file) => Some(self.upload(file, ev).await?),
            None => None,
        };
        let mut artifacts = Vec::with_capacity(self.artifacts.len());
        for (key, file) in &self.artifacts {
            artifacts.push((key.clone(), self.upload(file, ev).await?));
        }
        self.target.publish(main, artifacts).await
    }
}

impl Publish {
    async fn upload(&self, file: &File, ev: &mut Eval<'_>) -> Result<Upload, String> {
        let name = text(ev.template(&file.name)?, "name")?;
        let bytes = match &file.body {
            Body::Document(document) => {
                serde_json::to_vec(&ev.template(document)?).map_err(|e| e.to_string())?
            }
            Body::Base64(body) => BASE64
                .decode(text(ev.template(body)?, "body.base64")?.as_bytes())
                .map_err(|e| format!("{name}: body is not base64 ({e})"))?,
            Body::Url(url) => {
                let url = text(ev.template(url)?, "fromUrl")?;
                let location = self.target.pointer.join(&url)?;
                self.target.fetcher.bytes(&location).await?
            }
        };
        let pinned = match &file.sha256 {
            Some(sha256) => Some(text(ev.template(sha256)?, "sha256")?),
            None => None,
        };
        let bytes = verified(bytes, pinned.as_deref()).map_err(|e| format!("{name}: {e}"))?;
        Ok(Upload { name, bytes })
    }
}

fn text(value: Value, what: &str) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text),
        _ => Err(format!("{what} must be text")),
    }
}
