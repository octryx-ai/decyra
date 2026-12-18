//! Running received messages. A standard queue's messages run one per
//! job; a FIFO queue's messages of one group run as one job, one after
//! another, so a group is never processed in parallel while different
//! groups are. A message that does not complete stops its job: SQS
//! redelivers it after the visibility timeout, and the later messages of
//! its group only after it (or once it went to the DLQ). A body that is
//! not JSON is deleted unless the queue has a DLQ. After a stop, the
//! messages of a job not started yet go back to the queue at once.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use decyra_sdk::{Event, Mode, RunResult, Runner};
use serde_json::{Map, Value, json};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Interval;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::queue::{Message, SqsQueue};

/// The received messages in jobs: one each, or one per FIFO group in the
/// order SQS gave them.
pub(crate) fn jobs(messages: Vec<Message>, fifo: bool) -> Vec<Vec<Message>> {
    if !fifo {
        return messages.into_iter().map(|m| vec![m]).collect();
    }
    let mut groups: Vec<Vec<Message>> = Vec::new();
    for message in messages {
        match groups.iter_mut().find(|g| g[0].group == message.group) {
            Some(group) => group.push(message),
            None => groups.push(vec![message]),
        }
    }
    groups
}

/// One job's processing context.
pub(crate) struct Job {
    pub queue: Arc<SqsQueue>,
    pub tenant: Option<String>,
    pub runner: Arc<dyn Runner>,
    pub source: String,
    pub visibility: i32,
    /// The queue has a dead-letter queue (or SQS did not say): a body that
    /// cannot run is left to its redrive policy instead of deleted.
    pub dead_letters: bool,
    /// The consumer's stop: the running message finishes, the rest goes back.
    pub token: CancellationToken,
}

/// `messages` visible again at once (visibility 0), in their order, for
/// another consumer; a failure leaves a message to its visibility timeout.
pub(crate) async fn release(queue: &SqsQueue, source: &str, messages: &[Message]) {
    for message in messages {
        if let Err(error) = queue.extend(message, 0).await {
            warn!(queue = %source, message = %message.id, %error, "release failed");
        }
    }
}

impl Job {
    /// Runs `messages` in order under one concurrency `_slot`; stops at
    /// the first that is not acknowledged.
    pub(crate) async fn run(self, messages: Vec<Message>, _slot: OwnedSemaphorePermit) {
        // One ticker for the whole job: the messages waiting stay hidden too.
        let period = Duration::from_secs(u64::from(self.visibility.unsigned_abs()) / 2);
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        for at in 0..messages.len() {
            if self.token.is_cancelled() {
                release(&self.queue, &self.source, &messages[at..]).await;
                return;
            }
            if !self.process(&messages[at..], &mut ticker).await {
                let left = messages.len() - at - 1;
                if left > 0 {
                    let group = messages[at].group.as_deref().unwrap_or_default();
                    warn!(queue = %self.source, group, left, "group waits for the failed message; later messages left for redelivery");
                }
                return;
            }
        }
    }

    /// Runs the pipeline of `held[0]`, keeping every message of `held`
    /// hidden; true once it is acknowledged.
    async fn process(&self, held: &[Message], ticker: &mut Interval) -> bool {
        let message = &held[0];
        let Ok(payload) = serde_json::from_str::<Value>(&message.body) else {
            return self.reject(message).await;
        };
        let event = Event {
            payload,
            meta: self.meta(message),
        };
        let run = self.runner.run(event, Mode::Await);
        match self.keep_hidden(held, ticker, run).await {
            RunResult::Completed(_) => match self.queue.ack(message).await {
                Ok(()) => true,
                Err(error) => {
                    warn!(queue = %self.source, message = %message.id, %error, "ack failed");
                    false
                }
            },
            result => {
                warn!(queue = %self.source, message = %message.id, ?result, "not completed; left for redelivery");
                false
            }
        }
    }

    /// A body that is not JSON never runs: counted, then deleted, unless a
    /// dead-letter queue takes it after its receives (redelivered until
    /// then). True once deleted.
    async fn reject(&self, message: &Message) -> bool {
        decyra_sdk::ops::count_rejected(&self.source, "not_json");
        if self.dead_letters {
            warn!(queue = %self.source, message = %message.id, "body is not JSON; left for the dead-letter queue");
            return false;
        }
        warn!(queue = %self.source, message = %message.id, "body is not JSON; deleted");
        match self.queue.ack(message).await {
            Ok(()) => true,
            Err(error) => {
                warn!(queue = %self.source, message = %message.id, %error, "delete failed");
                false
            }
        }
    }

    /// `messageId`, `tenant`, and for a FIFO queue `messageGroupId` and
    /// `sequenceNumber`.
    fn meta(&self, message: &Message) -> Map<String, Value> {
        let mut meta = Map::new();
        meta.insert("messageId".into(), json!(message.id));
        if let Some(tenant) = &self.tenant {
            meta.insert("tenant".into(), json!(tenant));
        }
        if let Some(group) = &message.group {
            meta.insert("messageGroupId".into(), json!(group));
        }
        if let Some(sequence) = &message.sequence {
            meta.insert("sequenceNumber".into(), json!(sequence));
        }
        meta
    }

    /// Drives `run`, extending the visibility of `held` at half its timeout.
    async fn keep_hidden(
        &self,
        held: &[Message],
        ticker: &mut Interval,
        run: impl Future<Output = RunResult>,
    ) -> RunResult {
        tokio::pin!(run);
        loop {
            tokio::select! {
                result = &mut run => return result,
                _ = ticker.tick() => {
                    for message in held {
                        if let Err(error) = self.queue.extend(message, self.visibility).await {
                            warn!(queue = %self.source, message = %message.id, %error, "visibility extension failed");
                        }
                    }
                }
            }
        }
    }
}
