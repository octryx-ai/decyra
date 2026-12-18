//! Publishing to an SQS queue: one `SendMessage` per message, or through
//! the send buffer (`buffer.rs`). A FIFO queue takes the envelope's group
//! and deduplication id.

use std::time::Instant;

use decyra_sdk::{Envelope, Publisher, StateError, async_trait};
use serde_json::{Map, Value};

use crate::buffer::Outgoing;
use crate::queue::{SqsQueue, code, sdk};

#[async_trait]
impl Publisher for SqsQueue {
    async fn publish(
        &self,
        body: &Value,
        params: &Map<String, Value>,
        envelope: &Envelope,
        deadline: Instant,
    ) -> Result<String, StateError> {
        let queue_url = if self.is_template() {
            decyra_sdk::fill_placeholders(&self.queue_url, params).map_err(StateError::Invalid)?
        } else {
            self.queue_url.clone()
        };
        self.check_envelope(&queue_url, envelope).await?;
        let message = Outgoing {
            body: body.to_string(),
            group: envelope.group.clone(),
            deduplication: envelope.deduplication.clone(),
        };
        if let Some(buffers) = &self.buffers {
            buffers.push(&queue_url, message, deadline).await?;
            return Ok(String::new());
        }
        self.send_one(&queue_url, message, deadline).await
    }

    fn buffered(&self) -> bool {
        self.buffers.is_some()
    }

    fn grouped(&self) -> bool {
        self.fifo
    }
}

impl SqsQueue {
    /// The publish node checks the fields at load time; this guards other
    /// callers and asks a FIFO queue about content-based deduplication.
    async fn check_envelope(&self, url: &str, envelope: &Envelope) -> Result<(), StateError> {
        let has_fields = envelope.group.is_some() || envelope.deduplication.is_some();
        match (self.fifo, envelope.group.is_some()) {
            (true, false) => Err(StateError::Invalid(format!(
                "FIFO queue {url} needs a message group"
            ))),
            (false, _) if has_fields => Err(StateError::Invalid(format!(
                "queue {url} is not a FIFO queue: no message group or deduplication id"
            ))),
            (true, true) if envelope.deduplication.is_none() => {
                self.content_dedup.check(self, url).await
            }
            _ => Ok(()),
        }
    }

    async fn send_one(
        &self,
        url: &str,
        message: Outgoing,
        deadline: Instant,
    ) -> Result<String, StateError> {
        let call = (self.client.send_message())
            .queue_url(url)
            .message_body(message.body)
            .set_message_group_id(message.group)
            .set_message_deduplication_id(message.deduplication)
            .send();
        let started = Instant::now();
        let operation = "SendMessage";
        let finished = decyra_sdk::late::finish(&self.datasource, operation, deadline, call).await;
        let Some(output) = finished else {
            decyra_sdk::ops::record_call(&self.datasource, operation, started, Some("timeout"));
            return Err(StateError::Timeout);
        };
        let failed = output.as_ref().err().map(code);
        decyra_sdk::ops::record_call(&self.datasource, operation, started, failed.as_deref());
        Ok(output.map_err(|e| sdk(&e))?.message_id.unwrap_or_default())
    }
}
