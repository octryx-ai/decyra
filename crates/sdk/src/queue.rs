//! Publishing to queues.

use std::time::Instant;

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::state::StateError;

/// What a message carries besides its body. Ordered queues (SQS FIFO)
/// need a `group`; their order holds within a group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Envelope {
    /// The message group (SQS `MessageGroupId`).
    pub group: Option<String>,
    /// The deduplication id (SQS `MessageDeduplicationId`); without it an
    /// ordered queue must deduplicate by content.
    pub deduplication: Option<String>,
}

#[async_trait]
pub trait Publisher: Send + Sync {
    /// Sends `body` as JSON; returns the broker's message id. `params` fill
    /// placeholders of the destination, e.g. `{tenant}` in a queue URL.
    async fn publish(
        &self,
        body: &Value,
        params: &Map<String, Value>,
        envelope: &Envelope,
        deadline: Instant,
    ) -> Result<String, StateError>;

    /// True when `publish` only hands the message to a local send buffer:
    /// it returns before the broker has it, without a message id.
    fn buffered(&self) -> bool {
        false
    }

    /// True when the destination keeps order per message group (SQS FIFO):
    /// every message needs `Envelope::group`. A destination without groups
    /// takes neither a group nor a deduplication id.
    fn grouped(&self) -> bool {
        false
    }
}
