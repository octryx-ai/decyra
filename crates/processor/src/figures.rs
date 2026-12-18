//! Per-step figures for the instance report (`figures`,
//! `docs/delivery-contract.md` §2): per pipeline and node the calls, the
//! failures, the fallbacks taken, the wall time p50/p95 (in the buckets of
//! `decyra_node_seconds`, when those are on) and the CPU seconds (with
//! `DECYRA_NODE_CPU`), plus the fallback answers per entrypoint by reason.
//! Totals only grow; a report carries the difference to the last snapshot
//! the authoring system received, so a failed send loses nothing.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::metrics::Node;

/// Nodes followed at most (pipelines × nodes of a revision, and of earlier ones).
const MAX_NODES: usize = 4_000;
/// Nodes in one report at most, those with the most calls first.
const MAX_REPORTED: usize = 300;

/// Fallback answers by entrypoint and reason.
pub type Fallbacks = BTreeMap<(String, &'static str), u64>;

pub struct StepFigures {
    nodes: RwLock<HashMap<Node, Arc<Figures>>>,
    /// Upper bounds of the wall-time buckets; `None`: node times are off.
    bounds: Option<Vec<f64>>,
    /// Some node CPU time was recorded (`DECYRA_NODE_CPU`).
    cpu: AtomicBool,
    started: Instant,
}

#[derive(Default)]
struct Figures {
    calls: AtomicU64,
    failures: AtomicU64,
    fallbacks: AtomicU64,
    cpu_nanos: AtomicU64,
    buckets: Vec<AtomicU64>,
}

#[derive(Clone, Default)]
struct Totals {
    calls: u64,
    failures: u64,
    fallbacks: u64,
    cpu_nanos: u64,
    buckets: Vec<u64>,
}

/// What the last delivered report covered.
#[derive(Clone, Default)]
pub struct Snapshot {
    at: Option<Instant>,
    nodes: HashMap<Node, Totals>,
    fallbacks: Fallbacks,
}

impl Default for StepFigures {
    fn default() -> Self {
        Self {
            nodes: RwLock::default(),
            bounds: crate::node_buckets::active_bounds(),
            cpu: AtomicBool::new(false),
            started: Instant::now(),
        }
    }
}

impl StepFigures {
    /// A node finished: `ok` false when it failed and nothing took over.
    pub fn done(&self, node: &Node, took: Duration, ok: bool) {
        self.with(node, |f| {
            f.calls.fetch_add(1, Relaxed);
            if !ok {
                f.failures.fetch_add(1, Relaxed);
            }
            if let Some(bounds) = &self.bounds {
                let secs = took.as_secs_f64();
                let bucket = bounds.partition_point(|b| *b < secs);
                f.buckets[bucket].fetch_add(1, Relaxed);
            }
        });
    }

    /// The node failed and its `onError` took over.
    pub fn recovered(&self, node: &Node) {
        self.with(node, |f| f.fallbacks.fetch_add(1, Relaxed));
    }

    pub fn cpu(&self, node: &Node, cpu: Duration) {
        self.cpu.store(true, Relaxed);
        let nanos = u64::try_from(cpu.as_nanos()).unwrap_or(u64::MAX);
        self.with(node, |f| f.cpu_nanos.fetch_add(nanos, Relaxed));
    }

    fn with<T>(&self, node: &Node, apply: impl FnOnce(&Figures) -> T) {
        let nodes = self.nodes.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(figures) = nodes.get(node) {
            apply(figures);
            return;
        }
        drop(nodes);
        let mut nodes = self.nodes.write().unwrap_or_else(PoisonError::into_inner);
        if nodes.len() >= MAX_NODES && !nodes.contains_key(node) {
            return;
        }
        let width = self.bounds.as_ref().map_or(0, |b| b.len() + 1);
        let figures = nodes.entry(node.clone()).or_insert_with(|| {
            let buckets = (0..width).map(|_| AtomicU64::new(0)).collect();
            Arc::new(Figures {
                buckets,
                ..Figures::default()
            })
        });
        apply(figures);
    }

    /// The report part since `last`, and the snapshot to remember once it
    /// was delivered.
    pub fn since(&self, last: &Snapshot, fallbacks: Fallbacks) -> (Value, Snapshot) {
        let now = Instant::now();
        let totals = self.totals();
        let mut rows: Vec<(u64, Value)> = (totals.iter())
            .filter_map(|(node, now)| {
                let before = last.nodes.get(node).cloned().unwrap_or_default();
                self.row(node, &now.minus(&before))
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.0));
        let omitted = rows.len().saturating_sub(MAX_REPORTED);
        let nodes: Vec<Value> = rows.into_iter().take(MAX_REPORTED).map(|r| r.1).collect();
        let answers = (fallbacks.iter()).filter_map(|((entrypoint, reason), count)| {
            let count = count
                - last
                    .fallbacks
                    .get(&(entrypoint.clone(), reason))
                    .unwrap_or(&0);
            (count > 0).then(|| json!({"entrypoint": entrypoint, "reason": reason, "count": count}))
        });
        let seconds = now.duration_since(last.at.unwrap_or(self.started));
        let part = json!({
            "seconds": round(seconds.as_secs_f64(), 1),
            "nodes": nodes,
            "omittedNodes": omitted,
            "fallbacks": answers.collect::<Vec<_>>(),
        });
        let snapshot = Snapshot {
            at: Some(now),
            nodes: totals,
            fallbacks,
        };
        (part, snapshot)
    }

    fn totals(&self) -> HashMap<Node, Totals> {
        let nodes = self.nodes.read().unwrap_or_else(PoisonError::into_inner);
        let total = |f: &Figures| Totals {
            calls: f.calls.load(Relaxed),
            failures: f.failures.load(Relaxed),
            fallbacks: f.fallbacks.load(Relaxed),
            cpu_nanos: f.cpu_nanos.load(Relaxed),
            buckets: f.buckets.iter().map(|b| b.load(Relaxed)).collect(),
        };
        nodes.iter().map(|(n, f)| (n.clone(), total(f))).collect()
    }

    /// One node's row with its calls (for the order); `None` when idle.
    fn row(&self, node: &Node, delta: &Totals) -> Option<(u64, Value)> {
        if delta.calls == 0 && delta.fallbacks == 0 {
            return None;
        }
        let mut row = json!({
            "pipeline": node.pipeline, "node": node.node, "calls": delta.calls,
            "failures": delta.failures, "fallbacks": delta.fallbacks,
        });
        if let Some(bounds) = &self.bounds {
            row["p50Ms"] = json!(quantile(bounds, &delta.buckets, 0.5));
            row["p95Ms"] = json!(quantile(bounds, &delta.buckets, 0.95));
        }
        if self.cpu.load(Relaxed) {
            #[allow(clippy::cast_precision_loss)]
            let seconds = delta.cpu_nanos as f64 / 1e9;
            row["cpuSeconds"] = json!(round(seconds, 4));
        }
        Some((delta.calls, row))
    }
}

impl Totals {
    fn minus(&self, before: &Self) -> Self {
        let bucket = |i: usize, n: &u64| n.saturating_sub(*before.buckets.get(i).unwrap_or(&0));
        Self {
            calls: self.calls.saturating_sub(before.calls),
            failures: self.failures.saturating_sub(before.failures),
            fallbacks: self.fallbacks.saturating_sub(before.fallbacks),
            cpu_nanos: self.cpu_nanos.saturating_sub(before.cpu_nanos),
            buckets: self
                .buckets
                .iter()
                .enumerate()
                .map(|(i, n)| bucket(i, n))
                .collect(),
        }
    }
}

/// The `q` quantile in milliseconds, interpolated linearly within its
/// bucket like Prometheus' `histogram_quantile`; `None` without values.
fn quantile(bounds: &[f64], buckets: &[u64], q: f64) -> Option<f64> {
    let count: u64 = buckets.iter().sum();
    if count == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let rank = q * count as f64;
    let mut below = 0u64;
    for (i, &n) in buckets.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let (before, inside) = (below as f64, n as f64);
        below += n;
        if n == 0 || before + inside < rank {
            continue;
        }
        // Above the last bound only that bound is known.
        let Some(&upper) = bounds.get(i) else {
            return Some(round(bounds.last()? * 1e3, 3));
        };
        let lower = if i == 0 { 0.0 } else { bounds[i - 1] };
        let at = lower + (upper - lower) * (rank - before) / inside;
        return Some(round(at * 1e3, 3));
    }
    None
}

fn round(value: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    (value * scale).round() / scale
}
