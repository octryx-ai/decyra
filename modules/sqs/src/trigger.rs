//! Entrypoint type `sqs`: long-poll, run each message under a concurrency
//! limit, acknowledge only after the whole pipeline finished. While a
//! message runs, its visibility is extended so it is not delivered twice.
//! Failed messages stay for redelivery and, eventually, the DLQ; a body
//! that is not JSON is counted and deleted when the queue has no DLQ.
//! A FIFO queue's messages run per group, one after another (`job.rs`).
//! A stop (shutdown or a new revision) ends gracefully: no new receive, an
//! open long poll is left to return (at most `waitSeconds`), and messages
//! not started yet go back to the queue at once (visibility 0). Dropping an
//! open poll instead can leave it pending at the queue, which then hands
//! the next message to it: hidden for the visibility timeout, with its FIFO
//! group behind it.

use std::sync::Arc;
use std::time::Duration;

use decyra_sdk::{Config, Runner, Trigger, TriggerCx, TriggerType, parse_config};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::warn;

use crate::job::{Job, jobs};
use crate::queue::{Message, SqsQueue};

pub struct SqsTriggerType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TriggerConfig {
    /// Datasource of type `sqs` to consume from.
    queue_ref: String,
    /// Messages run at once; for a FIFO queue, groups run at once.
    #[serde(default = "default_concurrency")]
    concurrency: u16,
    /// Visibility per receive and per extension while the pipeline runs.
    #[serde(default = "default_visibility")]
    visibility_timeout_seconds: u16,
    /// Long-poll wait per receive, 1 to 20 seconds; a stop waits for the
    /// open poll at most this long.
    #[serde(default = "default_wait")]
    wait_seconds: u8,
    /// With `{tenant}` in the queue URL: one consumer per tenant, each
    /// setting `meta.tenant`.
    #[serde(default)]
    tenants: Vec<String>,
}

fn default_concurrency() -> u16 {
    10
}

fn default_visibility() -> u16 {
    30
}

fn default_wait() -> u8 {
    20
}

/// The queues a trigger consumes, each with its tenant (if any).
type Queues = Vec<(Option<String>, Arc<SqsQueue>)>;

struct SqsTrigger {
    entrypoint: String,
    /// One queue, or one per tenant.
    queues: Queues,
    concurrency: usize,
    visibility: i32,
    wait: i32,
}

impl TriggerType for SqsTriggerType {
    fn kind(&self) -> &'static str {
        "sqs"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<TriggerConfig>()
    }

    fn prepare(&self, config: &Config, cx: &TriggerCx<'_>) -> Result<Box<dyn Trigger>, String> {
        let config: TriggerConfig = parse_config(config)?;
        let name = &config.queue_ref;
        let queue = cx
            .connections
            .get(name)
            .and_then(decyra_sdk::Connection::native::<SqsQueue>)
            .ok_or_else(|| format!("Datasource '{name}' is not an sqs queue"))?;
        Ok(Box::new(SqsTrigger {
            entrypoint: name.clone(),
            queues: per_tenant(&queue, &config.tenants)?,
            concurrency: usize::from(config.concurrency.max(1)),
            visibility: i32::from(config.visibility_timeout_seconds.max(2)),
            wait: i32::from(config.wait_seconds.clamp(1, 20)),
        }))
    }
}

/// The queues to consume: the datasource's, or one per tenant for a URL
/// with `{tenant}`.
fn per_tenant(queue: &Arc<SqsQueue>, tenants: &[String]) -> Result<Queues, String> {
    match (queue.is_template(), tenants.is_empty()) {
        (false, true) => Ok(vec![(None, queue.clone())]),
        (false, false) => Err("tenants need {tenant} in the queue URL".into()),
        (true, true) => Err("a queue URL with placeholders needs tenants".into()),
        (true, false) => tenants
            .iter()
            .map(|tenant| {
                let params = serde_json::Map::from_iter([("tenant".to_owned(), json!(tenant))]);
                let resolved = queue.resolved(&params).map_err(|e| e.to_string())?;
                Ok((Some(tenant.clone()), Arc::new(resolved)))
            })
            .collect(),
    }
}

impl Trigger for SqsTrigger {
    fn start(&self, runner: Arc<dyn Runner>, tasks: &TaskTracker, token: CancellationToken) {
        for (tenant, queue) in &self.queues {
            self.consume(
                tenant.clone(),
                queue.clone(),
                runner.clone(),
                tasks,
                token.clone(),
            );
        }
    }
}

impl SqsTrigger {
    fn consume(
        &self,
        tenant: Option<String>,
        queue: Arc<SqsQueue>,
        runner: Arc<dyn Runner>,
        tasks: &TaskTracker,
        token: CancellationToken,
    ) {
        let consumer = Consumer {
            queue,
            tenant,
            source: self.entrypoint.clone(),
            slots: Arc::new(Semaphore::new(self.concurrency)),
            visibility: self.visibility,
            wait: self.wait,
            runner,
            tasks: tasks.clone(),
        };
        tasks.spawn(consumer.run(token));
    }
}

struct Consumer {
    queue: Arc<SqsQueue>,
    tenant: Option<String>,
    source: String,
    slots: Arc<Semaphore>,
    visibility: i32,
    wait: i32,
    runner: Arc<dyn Runner>,
    tasks: TaskTracker,
}

impl Consumer {
    async fn run(self, token: CancellationToken) {
        // Unknown counts as having one: nothing is deleted that might be kept.
        let dead_letters = self.queue.has_dead_letters().await.unwrap_or(true);
        loop {
            let first = tokio::select! {
                () = token.cancelled() => return,
                slot = self.slots.clone().acquire_owned() => match slot {
                    Ok(slot) => slot,
                    Err(_) => return,
                },
            };
            let max = i32::try_from(self.slots.available_permits() + 1).unwrap_or(10);
            // Not raced against the stop: an open poll returns within `wait`.
            let received = self.queue.receive(max, self.wait, self.visibility).await;
            match received {
                Ok(messages) if token.is_cancelled() => {
                    crate::job::release(&self.queue, &self.source, &messages).await;
                    return;
                }
                Ok(messages) => self.dispatch(messages, first, dead_letters, &token).await,
                Err(_) if token.is_cancelled() => return,
                Err(error) => {
                    warn!(queue = %self.source, %error, "receive failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    async fn dispatch(
        &self,
        messages: Vec<Message>,
        first: OwnedSemaphorePermit,
        dead_letters: bool,
        token: &CancellationToken,
    ) {
        let mut first = Some(first);
        for messages in jobs(messages, self.queue.is_fifo()) {
            let slot = if let Some(slot) = first.take() {
                Some(slot)
            } else {
                tokio::select! {
                    () = token.cancelled() => None,
                    slot = self.slots.clone().acquire_owned() => slot.ok(),
                }
            };
            let Some(slot) = slot else {
                crate::job::release(&self.queue, &self.source, &messages).await;
                continue;
            };
            let job = Job {
                queue: self.queue.clone(),
                tenant: self.tenant.clone(),
                runner: self.runner.clone(),
                source: self.source.clone(),
                visibility: self.visibility,
                dead_letters,
                token: token.clone(),
            };
            self.tasks.spawn(job.run(messages, slot));
        }
    }
}
