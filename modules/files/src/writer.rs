//! The background writer of one `file_write` step: a bounded queue the
//! step puts encoded records into without waiting, and a worker that
//! writes them on a blocking thread, rolls files and hands closed S3 files
//! to at most `UPLOADS` uploads at once.
//!
//! - Full queue: the step fails or drops the records (`onFull`), counted
//!   as `decyra_publish_dropped_total{reason="full"}`; it never waits.
//! - `decyra_publish_buffer_depth` counts records queued, not yet written.
//! - Shutdown (`decyra_sdk::drain`) and the end of the step's revision
//!   close every open file and wait for its upload.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_sdk::{async_trait, drain::Drain, ops};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::open::{Closed, Compression, Files};
use crate::path::NameTemplate;
use crate::target::Target;

/// Closed files uploading at once.
const UPLOADS: u32 = 2;
/// Most queue entries written in one blocking call.
const BATCH: usize = 256;

/// What every file of a writer is made of.
#[derive(Clone)]
pub struct Plan {
    /// Labels of the series.
    pub datasource: String,
    pub target: Arc<Target>,
    pub name: NameTemplate,
    /// Bytes each file starts with (the CSV header).
    pub header: Vec<u8>,
    pub compression: Compression,
    pub roll_bytes: Option<u64>,
    pub roll_millis: Option<i64>,
    pub max_open: usize,
}

/// Milliseconds since the Unix epoch (UTC); file names and time windows.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        jiff::Timestamp::now().as_millisecond()
    }
}

/// Records of one step for one directory, encoded.
pub struct Entry {
    pub directory: String,
    pub lines: Vec<u8>,
    pub records: u64,
}

enum Message {
    Write(Entry),
    Flush(oneshot::Sender<()>),
}

pub struct Writer {
    sender: mpsc::Sender<Message>,
    datasource: String,
}

/// The queue had no room.
#[derive(Debug)]
pub struct Full;

impl Writer {
    /// Starts the worker (inside a Tokio runtime) and registers the writer
    /// for shutdown; it ends once the writer is dropped and its files closed.
    /// `check_every` is how often idle files are checked for their window.
    pub fn start(
        plan: Plan,
        capacity: usize,
        check_every: Duration,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        let (sender, receiver) = mpsc::channel(capacity.max(1));
        let datasource = plan.datasource.clone();
        let worker = Worker {
            plan: Arc::new(plan),
            clock,
            uploads: Arc::new(Semaphore::new(UPLOADS as usize)),
        };
        tokio::spawn(worker.run(receiver, check_every));
        let writer = Arc::new(Self { sender, datasource });
        let holder: Arc<dyn Drain> = writer.clone();
        decyra_sdk::drain::on_shutdown(Arc::downgrade(&holder));
        writer
    }

    /// Queues `entry` without waiting.
    pub fn push(&self, entry: Entry) -> Result<(), Full> {
        let records = entry.records;
        let delta = i64::try_from(records).unwrap_or(i64::MAX);
        ops::add_buffered(&self.datasource, delta);
        if self.sender.try_send(Message::Write(entry)).is_err() {
            ops::add_buffered(&self.datasource, -delta);
            ops::count_dropped(&self.datasource, "full", records);
            return Err(Full);
        }
        Ok(())
    }

    /// Writes what is queued, closes every open file and waits for the
    /// uploads; false when `until` came first.
    pub async fn flush(&self, until: Instant) -> bool {
        let (done, flushed) = oneshot::channel();
        let flushing = async {
            self.sender.send(Message::Flush(done)).await.ok()?;
            flushed.await.ok()
        };
        matches!(
            tokio::time::timeout_at(until.into(), flushing).await,
            Ok(Some(()))
        )
    }
}

#[async_trait]
impl Drain for Writer {
    async fn drain(&self, until: Instant) {
        if !self.flush(until).await {
            tracing::warn!(datasource = %self.datasource, "files not closed at shutdown");
        }
    }
}

struct Worker {
    plan: Arc<Plan>,
    clock: Arc<dyn Clock>,
    uploads: Arc<Semaphore>,
}

impl Worker {
    async fn run(self, mut receiver: mpsc::Receiver<Message>, check_every: Duration) {
        let mut files = Some(Files::new(self.plan.clone()));
        let mut tick = tokio::time::interval(check_every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let first = tokio::select! {
                message = receiver.recv() => message,
                _ = tick.tick() => {
                    let now = self.clock.now_ms();
                    files = self.blocking(files, move |f| f.roll(now)).await;
                    continue;
                }
            };
            let Some(first) = first else { break };
            let (entries, flush) = gather(first, &mut receiver);
            files = self.write(files, entries).await;
            if let Some(done) = flush {
                files = self.blocking(files, Files::close_all).await;
                self.uploaded().await;
                let _ = done.send(());
            }
        }
        files = self.blocking(files, Files::close_all).await;
        drop(files);
        self.uploaded().await;
    }

    async fn write(&self, files: Option<Files>, entries: Vec<Entry>) -> Option<Files> {
        let now = self.clock.now_ms();
        let queued: u64 = entries.iter().map(|e| e.records).sum();
        if files.is_none() {
            ops::count_dropped(&self.plan.datasource, "failed", queued);
        }
        let files = self
            .blocking(files, move |files| {
                let mut closed = Vec::new();
                for entry in &entries {
                    closed.extend(files.write(&entry.directory, &entry.lines, entry.records, now));
                }
                closed
            })
            .await;
        let delta = i64::try_from(queued).unwrap_or(i64::MAX);
        ops::add_buffered(&self.plan.datasource, -delta);
        files
    }

    /// Runs `work` on the files on a blocking thread and uploads what it closed.
    async fn blocking(
        &self,
        files: Option<Files>,
        work: impl FnOnce(&mut Files) -> Vec<Closed> + Send + 'static,
    ) -> Option<Files> {
        let mut files = files?;
        let done = tokio::task::spawn_blocking(move || {
            let closed = work(&mut files);
            (files, closed)
        });
        match done.await {
            Ok((files, closed)) => {
                for file in closed {
                    self.upload(file).await;
                }
                Some(files)
            }
            Err(why) => {
                tracing::error!(datasource = %self.plan.datasource, error = %why, "file writer stopped");
                None
            }
        }
    }

    async fn upload(&self, file: Closed) {
        let Ok(slot) = self.uploads.clone().acquire_owned().await else {
            return;
        };
        let plan = self.plan.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let target = &plan.target;
            if !(target.upload(&plan.datasource, &file.staging, &file.relative)).await {
                ops::count_dropped(&plan.datasource, "failed", file.records);
            }
        });
    }

    /// Waits until no upload is running.
    async fn uploaded(&self) {
        let _all = self.uploads.acquire_many(UPLOADS).await;
    }
}

/// The first message and what else is queued, up to the next flush.
fn gather(
    first: Message,
    receiver: &mut mpsc::Receiver<Message>,
) -> (Vec<Entry>, Option<oneshot::Sender<()>>) {
    let mut entries = Vec::new();
    let mut next = Some(first);
    while let Some(message) = next.take() {
        match message {
            Message::Write(entry) => entries.push(entry),
            Message::Flush(done) => return (entries, Some(done)),
        }
        if entries.len() < BATCH {
            next = receiver.try_recv().ok();
        }
    }
    (entries, None)
}
