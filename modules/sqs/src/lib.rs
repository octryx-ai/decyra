//! Module `sqs`: a datasource offering a `Publisher`, and a trigger that
//! consumes a queue and acknowledges messages only after the pipeline ran.

mod batch;
mod buffer;
mod depth;
mod fifo;
mod job;
mod queue;
mod send;
mod trigger;

use std::sync::Arc;

use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;

pub use queue::{Message, SqsQueue};

decyra_sdk::register!("sqs", register);

fn register(registry: &mut Registry) {
    registry.datasource(Sqs);
    registry.trigger(trigger::SqsTriggerType);
}

/// Datasource config of type `sqs`.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct QueueConfig {
    /// The queue's URL.
    pub queue_url: String,
    /// The AWS region; by default the one of the AWS configuration.
    pub region: Option<String>,
    /// Another endpoint, e.g. a local emulator such as `ElasticMQ`.
    pub endpoint: Option<String>,
    /// How often to ask for the number of waiting messages
    /// (`decyra_queue_depth`); off when not set.
    pub depth_every_seconds: Option<u64>,
    /// Publish through a local send buffer in batches instead of one
    /// `SendMessage` per message (`buffer.rs`); off when not set.
    pub buffer: Option<BufferConfig>,
}

/// The send buffer of a queue datasource.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BufferConfig {
    /// Messages the buffer holds per queue URL.
    #[serde(default = "default_capacity")]
    pub capacity: usize,
    /// How long the first message waits for others to fill a batch of 10.
    #[serde(default = "default_linger")]
    pub linger_ms: u64,
    /// Batches sent at once per queue URL.
    #[serde(default = "default_senders")]
    pub senders: usize,
    /// What `publish` does when the buffer is full.
    #[serde(default)]
    pub on_full: OnFull,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OnFull {
    /// Count it (`decyra_publish_dropped_total{reason="full"}`) and fail the node.
    #[default]
    Drop,
    /// Wait for room until the execution's deadline.
    Wait,
}

impl OnFull {
    fn waits(self) -> bool {
        matches!(self, Self::Wait)
    }
}

fn default_capacity() -> usize {
    10_000
}

fn default_linger() -> u64 {
    20
}

fn default_senders() -> usize {
    4
}

struct Sqs;

#[async_trait]
impl DatasourceType for Sqs {
    fn kind(&self) -> &'static str {
        "sqs"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<QueueConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: QueueConfig = parse_config(config)?;
        let queue = SqsQueue::connect(&config).await.named(cx.datasource());
        let queue = Arc::new(queue.with_buffer(config.buffer.as_ref()));
        if let Some(seconds) = config.depth_every_seconds {
            depth::watch(&queue, seconds)?;
        }
        Ok(Connection {
            publisher: Some(queue.clone()),
            native: vec![queue],
            ..Connection::default()
        })
    }
}
