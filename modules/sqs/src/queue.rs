//! One SQS queue on the official AWS SDK: publishing, and receiving for triggers.

use std::sync::Arc;
use std::time::Duration;

use aws_sdk_sqs::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_sqs::types::MessageSystemAttributeName;
use aws_sdk_sqs::{Client, Config};
use decyra_sdk::StateError;
use serde_json::{Map, Value};

use crate::QueueConfig;

/// One queue; cheap to clone, shares the SDK client.
#[derive(Clone)]
pub struct SqsQueue {
    pub(crate) client: Client,
    pub(crate) queue_url: String,
    /// The datasource's name (labels of its series).
    pub(crate) datasource: String,
    /// The send buffer, with `buffer` in the config.
    pub(crate) buffers: Option<Arc<crate::buffer::Buffers>>,
    /// A FIFO queue: the URL ends in `.fifo`.
    pub(crate) fifo: bool,
    /// Whether each FIFO queue deduplicates by content, once asked.
    pub(crate) content_dedup: Arc<crate::fifo::ContentDedup>,
}

/// A received message; acknowledge it with [`SqsQueue::ack`].
#[derive(Debug, Clone)]
pub struct Message {
    pub id: String,
    pub body: String,
    /// The message group (FIFO queues only).
    pub group: Option<String>,
    /// The position within the queue SQS gave it (FIFO queues only).
    pub sequence: Option<String>,
    receipt: String,
}

impl SqsQueue {
    pub async fn connect(spec: &QueueConfig) -> Self {
        let config = decyra_aws::config(spec.region.as_deref(), spec.endpoint.as_deref()).await;
        Self {
            client: Client::new(&config),
            queue_url: spec.queue_url.clone(),
            datasource: String::new(),
            buffers: None,
            fifo: crate::fifo::is_fifo(&spec.queue_url),
            content_dedup: Arc::default(),
        }
    }

    /// The same queue, its series labelled with datasource `name`.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        name.clone_into(&mut self.datasource);
        self
    }

    /// The same queue, publishing through a send buffer.
    #[must_use]
    pub fn with_buffer(mut self, config: Option<&crate::BufferConfig>) -> Self {
        let fifo = self.fifo;
        self.buffers = config.map(|c| {
            crate::buffer::Buffers::new(self.client.clone(), &self.datasource, c.clone(), fifo)
        });
        self
    }

    /// True when the URL has placeholders, e.g. one queue per `{tenant}`.
    pub fn is_template(&self) -> bool {
        decyra_sdk::has_placeholders(&self.queue_url)
    }

    /// The same client on the queue the placeholders name.
    pub fn resolved(&self, params: &Map<String, Value>) -> Result<Self, StateError> {
        let queue_url =
            decyra_sdk::fill_placeholders(&self.queue_url, params).map_err(StateError::Invalid)?;
        Ok(Self {
            client: self.client.clone(),
            queue_url,
            datasource: self.datasource.clone(),
            buffers: None,
            fifo: self.fifo,
            content_dedup: self.content_dedup.clone(),
        })
    }

    /// True for a FIFO queue (the URL ends in `.fifo`).
    pub fn is_fifo(&self) -> bool {
        self.fifo
    }

    /// Long-polls for up to `max` (1..=10) messages, hidden from other
    /// consumers for `visibility_seconds`. From a FIFO queue, messages of
    /// one group come in their order, with group and sequence number.
    pub async fn receive(
        &self,
        max: i32,
        wait_seconds: i32,
        visibility_seconds: i32,
    ) -> Result<Vec<Message>, StateError> {
        let mut call = (self.client.receive_message())
            .queue_url(&self.queue_url)
            .max_number_of_messages(max.clamp(1, 10))
            .wait_time_seconds(wait_seconds)
            .visibility_timeout(visibility_seconds);
        if self.fifo {
            call = call
                .message_system_attribute_names(MessageSystemAttributeName::MessageGroupId)
                .message_system_attribute_names(MessageSystemAttributeName::SequenceNumber);
        }
        // The long poll itself waits `wait_seconds`; the timeout comes on top.
        let wait = Duration::from_secs(u64::from(wait_seconds.unsigned_abs()));
        let timeouts = decyra_aws::timeouts(wait + decyra_aws::operation_timeout());
        let call = call
            .customize()
            .config_override(Config::builder().timeout_config(timeouts));
        let output = call.send().await.map_err(|e| sdk(&e))?;
        Ok(output
            .messages
            .unwrap_or_default()
            .into_iter()
            .filter_map(message)
            .collect())
    }

    /// Keeps a message in flight hidden for another `seconds`.
    pub async fn extend(&self, message: &Message, seconds: i32) -> Result<(), StateError> {
        self.client
            .change_message_visibility()
            .queue_url(&self.queue_url)
            .receipt_handle(&message.receipt)
            .visibility_timeout(seconds)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| sdk(&e))
    }

    /// Deletes the message; until then SQS redelivers it after the visibility timeout.
    pub async fn ack(&self, message: &Message) -> Result<(), StateError> {
        let call = (self.client.delete_message())
            .queue_url(&self.queue_url)
            .receipt_handle(&message.receipt)
            .send();
        let code = |e: &SdkError<_>| code(e);
        (decyra_sdk::ops::timed(&self.datasource, "DeleteMessage", code, call).await)
            .map(|_| ())
            .map_err(|e| sdk(&e))
    }
}

/// A received message, if SQS gave it an id and a receipt.
fn message(mut m: aws_sdk_sqs::types::Message) -> Option<Message> {
    let mut attribute = |name| (m.attributes.as_mut())?.remove(&name);
    let group = attribute(MessageSystemAttributeName::MessageGroupId);
    let sequence = attribute(MessageSystemAttributeName::SequenceNumber);
    Some(Message {
        id: m.message_id?,
        body: m.body.unwrap_or_default(),
        group,
        sequence,
        receipt: m.receipt_handle?,
    })
}

impl SqsQueue {
    /// Whether the queue sends failed messages to a dead-letter queue
    /// (`RedrivePolicy`); `None` when SQS did not say.
    pub async fn has_dead_letters(&self) -> Option<bool> {
        let name = aws_sdk_sqs::types::QueueAttributeName::RedrivePolicy;
        let call = (self.client.get_queue_attributes())
            .queue_url(&self.queue_url)
            .attribute_names(name.clone())
            .send();
        let code = |e: &SdkError<_>| code(e);
        let output = decyra_sdk::ops::timed(&self.datasource, "GetQueueAttributes", code, call);
        let attributes = output.await.ok()?.attributes.unwrap_or_default();
        Some(attributes.get(&name).is_some_and(|p| !p.trim().is_empty()))
    }
}

/// The AWS error code, or the kind of failure without one.
pub(crate) fn code<E: ProvideErrorMetadata>(error: &SdkError<E>) -> String {
    match (error.code(), error) {
        (Some(code), _) => code.to_owned(),
        (None, SdkError::TimeoutError(_)) => "timeout".to_owned(),
        (None, SdkError::DispatchFailure(_)) => "dispatch".to_owned(),
        _ => "error".to_owned(),
    }
}

pub(crate) fn sdk<E: ProvideErrorMetadata>(error: &SdkError<E>) -> StateError {
    StateError::Backend(error.code().unwrap_or("request failed").to_owned())
}
