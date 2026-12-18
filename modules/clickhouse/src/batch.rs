//! Client-side batching of `clickhouse_insert` (`batch` on the node): the
//! rows of many executions go to the server in one request, also for the
//! `input()`/`expressions` form, which the server does not batch itself.
//!
//! - A batch is sent when it holds `maxRows` rows or `maxWaitMs` after its
//!   first rows, whichever comes first; at most `concurrency` batches are
//!   on their way at once (each on one pooled connection). Waiting rows
//!   hold no connection.
//! - Each execution waits until its batch is written, so a queue trigger
//!   acknowledges a message only after its rows are stored (at least
//!   once). A failed batch fails every execution in it.
//! - `dedupToken`: the batch carries one token made of its members' tokens
//!   (SHA-256), so only the same batch sent again is dropped by the
//!   server. A single redelivered event lands in another batch and is
//!   stored again; deduplicate in the table (e.g. `ReplacingMergeTree`).

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::server::Server;

/// `batch` of `clickhouse_insert`; each value may be a `${setting:…}`.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct BatchConfig {
    /// Rows that send a batch at once.
    #[serde(default = "default_rows")]
    pub max_rows: usize,
    /// How long the first rows of a batch wait for more.
    #[serde(default = "default_wait")]
    pub max_wait_ms: u64,
    /// Batches on their way to the server at once.
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
}

fn default_rows() -> usize {
    1000
}

fn default_wait() -> u64 {
    200
}

fn default_concurrency() -> usize {
    2
}

/// The rows of one execution, waiting for their batch.
struct Item {
    body: Vec<u8>,
    rows: usize,
    token: Option<String>,
    deadline: Instant,
    done: oneshot::Sender<Result<(), String>>,
}

/// What every batch of a node sends with.
struct Target {
    server: Arc<Server>,
    sql: String,
    settings: Vec<(&'static str, String)>,
}

/// The batcher of one node; its worker starts with the first rows and
/// ends, after sending what it holds, when the node is dropped.
pub(crate) struct Batcher {
    config: BatchConfig,
    target: Arc<Target>,
    sender: OnceLock<mpsc::Sender<Item>>,
}

impl Batcher {
    pub fn new(
        config: BatchConfig,
        server: Arc<Server>,
        sql: String,
        settings: Vec<(&'static str, String)>,
    ) -> Self {
        let target = Arc::new(Target {
            server,
            sql,
            settings,
        });
        Self {
            config,
            target,
            sender: OnceLock::new(),
        }
    }

    /// Adds `rows` rows (`body`, JSON lines) and waits until they are written.
    pub async fn insert(
        &self,
        body: Vec<u8>,
        rows: usize,
        token: Option<String>,
        deadline: Instant,
    ) -> Result<(), String> {
        let (done, written) = oneshot::channel();
        let item = Item {
            body,
            rows,
            token,
            deadline,
            done,
        };
        let queued = tokio::time::timeout_at(deadline.into(), self.sender().send(item)).await;
        match queued {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err("batch worker stopped".into()),
            Err(_) => return Err("timed out waiting for room in the batch".into()),
        }
        match tokio::time::timeout_at(deadline.into(), written).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("batch dropped".into()),
            Err(_) => Err("timed out waiting for the batch".into()),
        }
    }

    fn sender(&self) -> &mpsc::Sender<Item> {
        self.sender.get_or_init(|| {
            let room = self.config.max_rows.max(1) * (self.config.concurrency.max(1) + 1);
            let (sender, receiver) = mpsc::channel(room);
            tokio::spawn(run(receiver, self.target.clone(), self.config.clone()));
            sender
        })
    }
}

async fn run(mut receiver: mpsc::Receiver<Item>, target: Arc<Target>, config: BatchConfig) {
    let concurrency = config.concurrency.max(1);
    let slots = Arc::new(Semaphore::new(concurrency));
    let wait = Duration::from_millis(config.max_wait_ms);
    while let Some(first) = receiver.recv().await {
        let until = tokio::time::Instant::now() + wait;
        let mut rows = first.rows;
        let mut items = vec![first];
        while rows < config.max_rows {
            let Ok(Some(item)) = tokio::time::timeout_at(until, receiver.recv()).await else {
                break;
            };
            rows += item.rows;
            items.push(item);
        }
        let Ok(slot) = slots.clone().acquire_owned().await else {
            break;
        };
        let target = target.clone();
        tokio::spawn(async move {
            let _slot = slot;
            flush(&target, items).await;
        });
    }
    let _ = slots
        .acquire_many(u32::try_from(concurrency).unwrap_or(u32::MAX))
        .await;
}

/// Sends the items as one insert and tells each how it went.
async fn flush(target: &Target, items: Vec<Item>) {
    let mut body = Vec::with_capacity(items.iter().map(|i| i.body.len()).sum());
    let mut tokens = Vec::new();
    let mut deadline = Instant::now();
    for item in &items {
        body.extend_from_slice(&item.body);
        tokens.extend(item.token.as_deref());
        deadline = deadline.max(item.deadline);
    }
    let mut settings = target.settings.clone();
    if !tokens.is_empty() {
        let token = decyra_sdk::sha256_hex(tokens.join("\n").as_bytes());
        settings.push(("insert_deduplication_token", token));
    }
    let result = target
        .server
        .insert(&target.sql, &body, &settings, deadline)
        .await;
    for item in items {
        let _ = item.done.send(result.clone());
    }
}
