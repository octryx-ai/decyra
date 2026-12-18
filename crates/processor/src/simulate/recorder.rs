//! The publisher a simulation gives its nodes: it records what it would
//! send in the journal (`shadow.rs`).

use std::sync::Arc;
use std::time::Instant;

use decyra_sdk::{Envelope, Publisher, StateError, async_trait};
use serde_json::{Map, Value, json};

use super::shadow::Journal;

pub(super) struct Recorder {
    pub(super) name: String,
    /// The real destination's, so a pipeline loads as it would for real.
    pub(super) grouped: bool,
    pub(super) journal: Arc<Journal>,
}

#[async_trait]
impl Publisher for Recorder {
    async fn publish(
        &self,
        body: &Value,
        params: &Map<String, Value>,
        envelope: &Envelope,
        _deadline: Instant,
    ) -> Result<String, StateError> {
        let mut published = self
            .journal
            .published
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entry = json!({"datasource": self.name, "params": params, "body": body});
        if let Some(group) = &envelope.group {
            entry["messageGroupId"] = json!(group);
        }
        if let Some(id) = &envelope.deduplication {
            entry["messageDeduplicationId"] = json!(id);
        }
        published.push(entry);
        Ok(format!("simulated-{}", published.len()))
    }

    fn grouped(&self) -> bool {
        self.grouped
    }
}
