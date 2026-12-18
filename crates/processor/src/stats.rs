//! Node statistics into `ClickHouse`, besides Prometheus: every finished node
//! as one row, buffered and sent in batches in the background. Rows that do
//! not fit the buffer are dropped and counted, so a slow or absent
//! `ClickHouse` never slows a pipeline. The table (see `docs/operations.md`):
//! `ts DateTime64(3), pipeline, node String, micros UInt64, ok Bool`.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Where the rows go (`DECYRA_STATS_*`).
#[derive(Clone)]
pub struct StatsSettings {
    /// `ClickHouse` HTTP interface, e.g. `http://clickhouse:8123`.
    pub url: String,
    /// `database.table` or `table`.
    pub table: String,
    pub user: Option<String>,
    pub password: Option<String>,
    /// Longest wait before a batch is sent.
    pub flush_every: Duration,
}

impl std::fmt::Debug for StatsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatsSettings").finish_non_exhaustive()
    }
}

const BUFFER: usize = 10_000;
const BATCH: usize = 1_000;

pub struct StatsSink {
    rows: mpsc::Sender<Value>,
    /// Rows lost because the buffer was full or a batch failed.
    pub dropped: AtomicU64,
}

impl StatsSink {
    pub fn start(settings: StatsSettings) -> Arc<Self> {
        let (rows, receiver) = mpsc::channel(BUFFER);
        let sink = Arc::new(Self {
            rows,
            dropped: AtomicU64::new(0),
        });
        tokio::spawn(send(receiver, settings, Arc::downgrade(&sink)));
        sink
    }

    pub fn record(&self, pipeline: &str, node: &str, took: Duration, ok: bool) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        let row = json!({"ts": ts.as_secs_f64(), "pipeline": pipeline, "node": node, "micros": micros, "ok": ok});
        if self.rows.try_send(row).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Sends a batch when it is full or `flush_every` passed; ends with the sink.
async fn send(
    mut receiver: mpsc::Receiver<Value>,
    settings: StatsSettings,
    sink: std::sync::Weak<StatsSink>,
) {
    let http = reqwest::Client::new();
    let mut batch = Vec::with_capacity(BATCH);
    loop {
        let deadline = tokio::time::sleep(settings.flush_every);
        tokio::pin!(deadline);
        while batch.len() < BATCH {
            tokio::select! {
                row = receiver.recv() => match row {
                    Some(row) => batch.push(row),
                    None => return,
                },
                () = &mut deadline => break,
            }
        }
        if batch.is_empty() {
            continue;
        }
        if !insert(&http, &settings, &batch).await
            && let Some(sink) = sink.upgrade()
        {
            tracing::warn!(rows = batch.len(), "node statistics not stored");
            sink.dropped
                .fetch_add(batch.len() as u64, Ordering::Relaxed);
        }
        batch.clear();
    }
}

/// One `INSERT … FORMAT JSONEachRow`; true when the server took it.
async fn insert(http: &reqwest::Client, settings: &StatsSettings, rows: &[Value]) -> bool {
    let query = format!("INSERT INTO {} FORMAT JSONEachRow", settings.table);
    let body = rows.iter().fold(String::new(), |mut body, row| {
        let _ = writeln!(body, "{row}");
        body
    });
    let mut request = http
        .post(&settings.url)
        .query(&[("query", query)])
        .body(body);
    if let Some(user) = &settings.user {
        request = request.header("X-ClickHouse-User", user);
    }
    if let Some(password) = &settings.password {
        request = request.header("X-ClickHouse-Key", password);
    }
    request.send().await.is_ok_and(|r| r.status().is_success())
}
