//! Buffered publishing (`buffer` on the datasource): `publish` puts the
//! message into a bounded local buffer per queue URL and returns; a worker
//! sends it with `SendMessageBatch` (up to 10 messages, once 10 are there
//! or `lingerMs` after the first), with up to `senders` batches at once.
//! An answer never waits for the broker, and its background part ends as
//! soon as the message is buffered.
//!
//! - Full buffer: `onFull: drop` (default) counts the message
//!   (`decyra_publish_dropped_total{reason="full"}`) and the node fails;
//!   `wait` waits for room until the execution's deadline.
//! - A failed batch or entry (not the sender's fault) is retried twice
//!   with backoff, then counted as `reason="failed"` and logged.
//! - On shutdown the processor drains every buffer (`decyra_sdk::drain`);
//!   messages left at the end of the grace period are lost.
//! - `decyra_publish_buffer_depth` counts messages buffered or being sent.
//! - A FIFO queue keeps the order of each group: one sender only, so a
//!   batch (with its retries) is done before the next goes; and a batch
//!   holds at most one message per group, so a failed entry cannot fall
//!   behind a later message of its group that was accepted.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use aws_sdk_sqs::Client;
use decyra_sdk::{StateError, async_trait, drain::Drain, ops};
use tokio::sync::{Notify, mpsc};

use crate::BufferConfig;

/// One message waiting to be sent.
#[derive(Debug, Clone)]
pub(crate) struct Outgoing {
    pub body: String,
    pub group: Option<String>,
    pub deduplication: Option<String>,
}

/// The buffers of one datasource, one per queue URL.
pub(crate) struct Buffers {
    client: Client,
    datasource: String,
    config: BufferConfig,
    fifo: bool,
    by_url: Mutex<HashMap<String, Arc<Buffer>>>,
}

/// One queue's buffer; the worker ends once the buffer is dropped and empty.
struct Buffer {
    sender: mpsc::Sender<Outgoing>,
    shared: Arc<Shared>,
}

/// What the worker and the publishers both see.
pub(crate) struct Shared {
    pub client: Client,
    pub url: String,
    pub datasource: String,
    /// A FIFO queue: at most one message per group in a batch.
    pub fifo: bool,
    /// Messages buffered or in a batch being sent.
    pub depth: AtomicI64,
    /// Woken whenever `depth` drops.
    pub sent: Notify,
}

impl Shared {
    /// `n` messages left the buffer (sent, or given up).
    pub fn done(&self, n: usize) {
        let n = i64::try_from(n).unwrap_or(i64::MAX);
        self.depth.fetch_sub(n, Ordering::AcqRel);
        ops::add_buffered(&self.datasource, -n);
        self.sent.notify_waiters();
    }
}

impl Buffers {
    pub fn new(client: Client, datasource: &str, config: BufferConfig, fifo: bool) -> Arc<Self> {
        let buffers = Arc::new(Self {
            client,
            datasource: datasource.to_owned(),
            config,
            fifo,
            by_url: Mutex::new(HashMap::new()),
        });
        let holder: Arc<dyn Drain> = buffers.clone();
        decyra_sdk::drain::on_shutdown(Arc::downgrade(&holder));
        buffers
    }

    /// Buffers `body` for `url`; see the module docs for a full buffer.
    pub async fn push(
        &self,
        url: &str,
        body: Outgoing,
        deadline: Instant,
    ) -> Result<(), StateError> {
        let buffer = self.buffer(url);
        // Counted first: the worker may send it before this returns.
        buffer.shared.depth.fetch_add(1, Ordering::AcqRel);
        ops::add_buffered(&self.datasource, 1);
        let result = if self.config.on_full.waits() {
            let room = buffer.sender.send(body);
            match tokio::time::timeout_at(deadline.into(), room).await {
                Ok(sent) => sent.map_err(|_| StateError::Backend("send buffer closed".into())),
                Err(_) => Err(StateError::Timeout),
            }
        } else {
            buffer.sender.try_send(body).map_err(|_| {
                ops::count_dropped(&self.datasource, "full", 1);
                StateError::Full("send buffer full".into())
            })
        };
        if result.is_err() {
            buffer.shared.done(1);
        }
        result
    }

    fn buffer(&self, url: &str) -> Arc<Buffer> {
        let mut by_url = self.by_url.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(buffer) = by_url.get(url) {
            return buffer.clone();
        }
        let (sender, receiver) = mpsc::channel(self.config.capacity.max(1));
        let shared = Arc::new(Shared {
            client: self.client.clone(),
            url: url.to_owned(),
            datasource: self.datasource.clone(),
            fifo: self.fifo,
            depth: AtomicI64::new(0),
            sent: Notify::new(),
        });
        let linger = Duration::from_millis(self.config.linger_ms);
        let senders = if self.fifo {
            1
        } else {
            self.config.senders.max(1)
        };
        tokio::spawn(crate::batch::run(receiver, shared.clone(), linger, senders));
        let buffer = Arc::new(Buffer { sender, shared });
        by_url.insert(url.to_owned(), buffer.clone());
        buffer
    }
}

#[async_trait]
impl Drain for Buffers {
    /// Waits until every buffer of the datasource is sent, or `until`.
    async fn drain(&self, until: Instant) {
        let buffers: Vec<_> = {
            let by_url = self.by_url.lock().unwrap_or_else(PoisonError::into_inner);
            by_url.values().map(|b| b.shared.clone()).collect()
        };
        for shared in buffers {
            while shared.depth.load(Ordering::Acquire) > 0 && Instant::now() < until {
                let sent = shared.sent.notified();
                let _ = tokio::time::timeout(Duration::from_millis(50), sent).await;
            }
            let left = shared.depth.load(Ordering::Acquire);
            if left > 0 {
                tracing::warn!(datasource = %shared.datasource, left, "send buffer not empty at shutdown");
            }
        }
    }
}
