//! Operational series that modules feed and the processor shows next to
//! its own (`decyra_*`): calls to other systems (time and errors), `DynamoDB`
//! capacity and rejected conditional writes, queue depth and skipped index
//! rows. Process-wide; labels carry names only, never payload values.

use std::future::Future;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::time::Instant;

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use prometheus_client::registry::Registry;

/// One kind of call: the datasource and what was asked (e.g. `GetItem`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Call {
    pub datasource: String,
    pub operation: String,
}

/// A failed call with the error code the other system gave (e.g. an AWS
/// error code, an HTTP status), or a class such as `timeout`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct CallError {
    pub datasource: String,
    pub operation: String,
    pub code: String,
}

/// Capacity a `DynamoDB` table reported, by `kind` (`read` or `write`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Capacity {
    pub datasource: String,
    pub table: String,
    pub kind: &'static str,
}

/// A conditional write the store refused (someone else wrote first).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Conflict {
    pub datasource: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Queue {
    pub datasource: String,
}

/// Rows an index left out (`onInvalid: skip`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Skipped {
    pub datasource: String,
    pub index: String,
}

/// A call that went on after its caller stopped waiting (`late::finish`):
/// `finished` (its connection stays pooled) or `abandoned` (after the grace).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Late {
    pub datasource: String,
    pub operation: String,
    pub outcome: &'static str,
}

/// Messages a send buffer gave up, by `reason` (`full`, `failed`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Dropped {
    pub datasource: String,
    pub reason: &'static str,
}

/// Messages a trigger gave up on, by `reason` (`not_json`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Rejected {
    pub source: String,
    pub reason: &'static str,
}

pub struct Ops {
    pub dependency_seconds: Family<Call, Histogram>,
    pub dependency_errors: Family<CallError, Counter>,
    pub capacity: Family<Capacity, Counter<f64, AtomicU64>>,
    pub conflicts: Family<Conflict, Counter>,
    pub queue_depth: Family<Queue, Gauge>,
    pub skipped_rows: Family<Skipped, Counter>,
    pub late: Family<Late, Counter>,
    pub buffer_depth: Family<Queue, Gauge>,
    pub dropped: Family<Dropped, Counter>,
    pub rejected: Family<Rejected, Counter>,
}

fn call_histogram() -> Histogram {
    // 0.1 ms .. ~13 s
    Histogram::new(exponential_buckets(0.000_1, 2.0, 18))
}

/// The process's operational series.
pub fn ops() -> &'static Ops {
    static OPS: OnceLock<Ops> = OnceLock::new();
    OPS.get_or_init(|| Ops {
        dependency_seconds: Family::new_with_constructor(call_histogram as fn() -> Histogram),
        dependency_errors: Family::default(),
        capacity: Family::default(),
        conflicts: Family::default(),
        queue_depth: Family::default(),
        skipped_rows: Family::default(),
        late: Family::default(),
        buffer_depth: Family::default(),
        dropped: Family::default(),
        rejected: Family::default(),
    })
}

/// Adds the operational series to `registry` (prefix `decyra` there).
pub fn register_ops(registry: &mut Registry) {
    let ops = ops();
    registry.register(
        "dependency_seconds",
        "Time of each call to another system, by datasource and operation",
        ops.dependency_seconds.clone(),
    );
    registry.register(
        "dependency_errors",
        "Failed calls to another system, by datasource, operation and code",
        ops.dependency_errors.clone(),
    );
    registry.register(
        "dynamodb_capacity_units",
        "Capacity units DynamoDB reported, by datasource, table and kind",
        ops.capacity.clone(),
    );
    registry.register(
        "write_conflicts",
        "Conditional writes refused because the item changed, by datasource and target",
        ops.conflicts.clone(),
    );
    registry.register(
        "queue_depth",
        "Messages waiting in a queue (ApproximateNumberOfMessages), by datasource",
        ops.queue_depth.clone(),
    );
    registry.register(
        "index_rows_skipped",
        "Invalid rows an index left out (onInvalid: skip), by datasource and index",
        ops.skipped_rows.clone(),
    );
    registry.register_collector(Box::new(crate::hits::ListHitsCollector));
    register_buffers(registry);
}

/// The series of calls left to finish and of send buffers.
fn register_buffers(registry: &mut Registry) {
    let ops = ops();
    registry.register(
        "dependency_late",
        "Calls that went on after their caller stopped waiting, by datasource, operation and outcome",
        ops.late.clone(),
    );
    registry.register(
        "publish_buffer_depth",
        "Messages waiting in a send buffer (buffered publish), by datasource",
        ops.buffer_depth.clone(),
    );
    registry.register(
        "publish_dropped",
        "Messages a send buffer gave up, by datasource and reason (full, failed)",
        ops.dropped.clone(),
    );
    registry.register(
        "trigger_rejected",
        "Messages a trigger could not run and gave up on, by source and reason",
        ops.rejected.clone(),
    );
}

/// Records one finished call: its time, and its error code if it failed.
pub fn record_call(datasource: &str, operation: &str, started: Instant, error: Option<&str>) {
    let call = Call {
        datasource: datasource.to_owned(),
        operation: operation.to_owned(),
    };
    let ops = ops();
    (ops.dependency_seconds.get_or_create(&call)).observe(started.elapsed().as_secs_f64());
    if let Some(code) = error {
        let error = CallError {
            datasource: call.datasource,
            operation: call.operation,
            code: code.to_owned(),
        };
        ops.dependency_errors.get_or_create(&error).inc();
    }
}

/// Runs `call` and records it; `code` names the error of a failed one.
pub async fn timed<T, E>(
    datasource: &str,
    operation: &str,
    code: impl FnOnce(&E) -> String,
    call: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let started = Instant::now();
    let result = call.await;
    let error = result.as_ref().err().map(code);
    record_call(datasource, operation, started, error.as_deref());
    result
}

/// Adds capacity units a `DynamoDB` answer reported.
pub fn add_capacity(datasource: &str, table: &str, kind: &'static str, units: f64) {
    if units > 0.0 {
        let labels = Capacity {
            datasource: datasource.to_owned(),
            table: table.to_owned(),
            kind,
        };
        ops().capacity.get_or_create(&labels).inc_by(units);
    }
}

/// Counts a conditional write the store refused.
pub fn count_conflict(datasource: &str, target: &str) {
    let labels = Conflict {
        datasource: datasource.to_owned(),
        target: target.to_owned(),
    };
    ops().conflicts.get_or_create(&labels).inc();
}

/// Counts a call that went on after its caller stopped waiting.
pub fn count_late(datasource: &str, operation: &str, outcome: &'static str) {
    let labels = Late {
        datasource: datasource.to_owned(),
        operation: operation.to_owned(),
        outcome,
    };
    ops().late.get_or_create(&labels).inc();
}

/// Changes the number of messages in a datasource's send buffers by `delta`.
pub fn add_buffered(datasource: &str, delta: i64) {
    let labels = Queue {
        datasource: datasource.to_owned(),
    };
    ops().buffer_depth.get_or_create(&labels).inc_by(delta);
}

/// Counts messages a send buffer gave up.
pub fn count_dropped(datasource: &str, reason: &'static str, messages: u64) {
    let labels = Dropped {
        datasource: datasource.to_owned(),
        reason,
    };
    ops().dropped.get_or_create(&labels).inc_by(messages);
}

/// Counts a message a trigger gave up on.
pub fn count_rejected(source: &str, reason: &'static str) {
    let labels = Rejected {
        source: source.to_owned(),
        reason,
    };
    ops().rejected.get_or_create(&labels).inc();
}

/// Sets the number of messages waiting in a queue.
pub fn set_queue_depth(datasource: &str, messages: i64) {
    let labels = Queue {
        datasource: datasource.to_owned(),
    };
    ops().queue_depth.get_or_create(&labels).set(messages);
}

/// Counts rows an index left out.
pub fn count_skipped(datasource: &str, index: &str, rows: u64) {
    let labels = Skipped {
        datasource: datasource.to_owned(),
        index: index.to_owned(),
    };
    ops().skipped_rows.get_or_create(&labels).inc_by(rows);
}

/// The series as Prometheus text, as the processor shows them.
pub fn text() -> String {
    let mut registry = Registry::with_prefix("decyra");
    register_ops(&mut registry);
    let mut text = String::new();
    // Writing into a String cannot fail.
    let _ = prometheus_client::encoding::text::encode_registry(&mut text, &registry);
    text
}
