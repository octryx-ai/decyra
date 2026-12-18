//! Module `publish`: the `publish` node sends a message through any
//! datasource offering a `Publisher` (sqs, …).

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Envelope, Eval, Node, NodeType, Publisher, Registry, Template, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

decyra_sdk::register!("publish", register);

fn register(registry: &mut Registry) {
    registry.node(PublishType);
}

struct PublishType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PublishConfig {
    /// The store the message goes to (e.g. of type `sqs`).
    datasource_ref: String,
    /// The message (a template); a record or list is sent as JSON.
    body: Value,
    /// Fill destination placeholders, e.g. `{tenant: "${meta.tenant}"}`.
    #[serde(default)]
    params: Option<Value>,
    /// The message group of an SQS FIFO queue (`.fifo`), e.g.
    /// `"${event.account}"`: order holds within a group. Required for a
    /// FIFO queue, refused for a standard one.
    #[serde(default)]
    message_group_id: Option<String>,
    /// The deduplication id of an SQS FIFO queue, e.g. `"${event.id}"`.
    /// Without it the queue must have content-based deduplication.
    #[serde(default)]
    message_deduplication_id: Option<String>,
}

struct Publish {
    queue: Arc<dyn Publisher>,
    body: Template,
    params: Option<Template>,
    group: Option<Template>,
    deduplication: Option<Template>,
}

impl NodeType for PublishType {
    fn kind(&self) -> &'static str {
        "publish"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<PublishConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: PublishConfig = parse_config(config)?;
        let name = &config.datasource_ref;
        let queue = cx
            .connection(name)?
            .publisher
            .clone()
            .ok_or_else(|| format!("Datasource '{name}' cannot publish"))?;
        check_groups(name, queue.grouped(), &config)?;
        let mut text = |t: &Option<String>| {
            (t.as_ref())
                .map(|t| cx.template(&Value::String(t.clone())))
                .transpose()
        };
        let group = text(&config.message_group_id)?;
        let deduplication = text(&config.message_deduplication_id)?;
        Ok(Box::new(Publish {
            queue,
            body: cx.template(&config.body)?,
            params: config.params.as_ref().map(|p| cx.template(p)).transpose()?,
            group,
            deduplication,
        }))
    }
}

/// A FIFO queue needs a group; a standard queue takes neither field.
fn check_groups(name: &str, grouped: bool, config: &PublishConfig) -> Result<(), String> {
    let group = config.message_group_id.is_some();
    let deduplication = config.message_deduplication_id.is_some();
    if grouped && !group {
        return Err(format!(
            "Datasource '{name}' is a FIFO queue (.fifo): publish needs messageGroupId"
        ));
    }
    if !grouped && (group || deduplication) {
        return Err(format!(
            "Datasource '{name}' is not a FIFO queue: messageGroupId and \
             messageDeduplicationId apply only to a queue URL ending in .fifo"
        ));
    }
    Ok(())
}

/// Output: `{"messageId": …}`; from a buffered queue `{"messageId": null,
/// "buffered": true}`, as the broker has not seen the message yet.
#[async_trait]
impl Node for Publish {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let params = match &self.params {
            Some(template) => match ev.template(template)? {
                Value::Object(map) => map,
                other => return Err(format!("params must be an object, got {other}")),
            },
            None => serde_json::Map::new(),
        };
        let envelope = Envelope {
            group: text(ev, self.group.as_ref(), "messageGroupId")?,
            deduplication: text(ev, self.deduplication.as_ref(), "messageDeduplicationId")?,
        };
        let body = ev.template(&self.body)?;
        let id = self
            .queue
            .publish(&body, &params, &envelope, ev.deadline)
            .await;
        let id = id.map_err(|e| e.to_string())?;
        if self.queue.buffered() {
            return Ok(json!({ "messageId": null, "buffered": true }));
        }
        Ok(json!({ "messageId": id }))
    }
}

/// A non-empty text (a number becomes its digits) from `template`.
fn text(
    ev: &mut Eval<'_>,
    template: Option<&Template>,
    field: &str,
) -> Result<Option<String>, String> {
    let Some(template) = template else {
        return Ok(None);
    };
    let text = match ev.template(template)? {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        other => return Err(format!("{field} must be a text, got {other}")),
    };
    if text.is_empty() {
        return Err(format!("{field} is empty"));
    }
    Ok(Some(text))
}
