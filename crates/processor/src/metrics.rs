//! Prometheus metrics. Labels carry names only, never payload values;
//! business counts (`metric` nodes) carry the labels the flow chose, bounded.
//! Families the bundle declares follow the platform's series (`families`).

use crate::node_buckets::histogram as node_histogram;
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use prometheus_client::registry::Registry;

mod business;
pub(crate) mod node_times;

use business::register_business;

/// Business counts by label set (`metric`, `pipeline`, the flow's labels).
pub type BusinessCounts = Family<Vec<(String, String)>, Counter<f64, std::sync::atomic::AtomicU64>>;

/// Business gauges by label set, like the counts.
pub type BusinessGauges = Family<Vec<(String, String)>, Gauge<f64, std::sync::atomic::AtomicU64>>;

/// Label sets of business counts seen so far, shared with the observer.
pub(crate) type SeenLabels =
    std::sync::Arc<std::sync::Mutex<std::collections::HashSet<Vec<(String, String)>>>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Execution {
    pub pipeline: String,
    pub outcome: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Node {
    pub pipeline: String,
    pub node: String,
}

/// `result`: `hit`, `miss`, `error` (read from the store instead),
/// `write_error`, `full` (no room, not paused), `skipped` (paused after a
/// failure), `misconfigured` (server without memory limit or eviction).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Cache {
    pub datasource: String,
    pub result: &'static str,
}

pub type Reloads = Family<Reload, Counter>;
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Reload {
    pub result: &'static str,
}

pub struct Metrics {
    registry: Registry,
    pub executions: Family<Execution, Counter>,
    /// Seconds until the response (or completion without `respond`), by
    /// pipeline and the same outcome as `executions`.
    pub latency: Family<Execution, Histogram>,
    pub reloads: Reloads,
    /// Re-reads of the request port's TLS material (`listener::reload`).
    pub tls_reloads: Reloads,
    /// Wall time of every node (traceability: where a pipeline spends time).
    pub nodes: Family<crate::node_labels::NodeIn, Histogram>,
    /// Nodes that failed (a fallback may have taken over).
    pub node_failures: Family<crate::node_labels::NodeIn, Counter>,
    pub cache: Family<Cache, Counter>,
    /// Business counts of `metric` nodes; labels `metric`, `pipeline`, own.
    pub business: BusinessCounts,
    /// Business gauges of `metric` nodes with `kind: gauge`.
    pub business_gauges: BusinessGauges,
    /// Label sets seen; beyond `MAX_BUSINESS` new ones are dropped.
    business_seen: SeenLabels,
    /// Per-step figures for the instance report.
    pub steps: std::sync::Arc<crate::figures::StepFigures>,
    /// Node statistics into `ClickHouse`, when configured.
    pub stats: Option<std::sync::Arc<crate::stats::StatsSink>>,
    /// Fields outside the input contracts (`/_decyra/unknown-fields`) and
    /// invalid values of named ones (`/_decyra/invalid-fields`).
    pub fields: std::sync::Arc<crate::fields::FieldCounts>,
    /// Families the active revision declares.
    pub families: crate::families::Families,
    /// Objects of pointer files: fetches and the local cache.
    pub artifacts: crate::artifacts::ArtifactMetrics,
    /// Workbench calls on drafts already loaded.
    pub workbench: crate::workbench::DraftMetrics,
    /// Requests in flight and fallback answers per entrypoint.
    pub traffic: crate::traffic::Traffic,
    /// Generations and release of the active revision.
    pub sources: crate::sources::Sources,
    /// `process_*`, without the prefix.
    process: Registry,
}

fn latency_histogram() -> Histogram {
    // 0.25 ms .. ~4 s
    Histogram::new(exponential_buckets(0.000_25, 2.0, 15))
}

impl Default for Metrics {
    fn default() -> Self {
        let mut metrics = Self {
            registry: Registry::with_prefix("decyra"),
            executions: Family::default(),
            latency: Family::new_with_constructor(latency_histogram as fn() -> Histogram),
            reloads: Family::default(),
            tls_reloads: Family::default(),
            nodes: Family::new_with_constructor(node_histogram as fn() -> Histogram),
            node_failures: Family::default(),
            cache: Family::default(),
            fields: std::sync::Arc::default(),
            business: Family::default(),
            business_gauges: Family::default(),
            business_seen: std::sync::Arc::default(),
            steps: std::sync::Arc::default(),
            stats: None,
            families: crate::families::Families::default(),
            artifacts: crate::artifacts::ArtifactMetrics::default(),
            workbench: crate::workbench::DraftMetrics::default(),
            traffic: crate::traffic::Traffic::default(),
            sources: crate::sources::Sources::default(),
            process: Registry::default(),
        };
        Self::register(&mut metrics);
        metrics
    }
}

impl Metrics {
    fn register(metrics: &mut Self) {
        let r = &mut metrics.registry;
        r.register(
            "executions",
            "Executions by pipeline and outcome",
            metrics.executions.clone(),
        );
        r.register(
            "latency_seconds",
            "Time to response by pipeline and outcome",
            metrics.latency.clone(),
        );
        Self::register_reloads(r, &metrics.reloads, &metrics.tls_reloads);
        r.register(
            "node_seconds",
            "Wall time of each node by pipeline",
            metrics.nodes.clone(),
        );
        r.register(
            "node_failures",
            "Failed nodes by pipeline",
            metrics.node_failures.clone(),
        );
        r.register(
            "state_cache",
            "Cached reads and writes by datasource and result",
            metrics.cache.clone(),
        );
        register_business(r, metrics.business.clone(), metrics.business_gauges.clone());
        metrics.artifacts.register(r);
        metrics.workbench.register(r);
        metrics.fields.invalid.register(r);
        r.register_collector(Box::new(crate::script_logs::ScriptLogs));
        metrics.traffic.register(r);
        r.register_collector(Box::new(metrics.sources.clone()));
        crate::node_cpu::register_operational(r);
        (metrics.process).register_collector(Box::new(crate::process::Process::default()));
    }

    fn register_reloads(r: &mut Registry, bundle: &Reloads, tls: &Reloads) {
        r.register(
            "reloads",
            "Bundle reload attempts by result (activated, rejected, unresolved)",
            bundle.clone(),
        );
        r.register(
            "tls_reload",
            "TLS material re-reads by result (renewed, unchanged, rejected)",
            tls.clone(),
        );
    }
}

impl Metrics {
    /// The observer that feeds the node metrics and the revision's `families`.
    pub fn node_times(
        &self,
        families: std::sync::Arc<crate::families::Prepared>,
        bundle: &decyra_model::Bundle,
    ) -> (
        std::sync::Arc<crate::node_labels::NodeLabels>,
        std::sync::Arc<dyn decyra_engine::NodeObserver>,
    ) {
        let labels = std::sync::Arc::new(crate::node_labels::NodeLabels::of(bundle));
        let observer = std::sync::Arc::new(node_times::NodeTimes {
            nodes: self.nodes.clone(),
            failures: self.node_failures.clone(),
            labels: std::sync::Arc::clone(&labels),
            business: self.business.clone(),
            business_gauges: self.business_gauges.clone(),
            business_seen: std::sync::Arc::clone(&self.business_seen),
            steps: std::sync::Arc::clone(&self.steps),
            stats: self.stats.clone(),
            families,
        });
        (labels, observer)
    }

    /// The metrics, with node statistics also sent to `stats`.
    pub fn with_stats(stats: Option<std::sync::Arc<crate::stats::StatsSink>>) -> Self {
        Self {
            stats,
            ..Self::default()
        }
    }

    /// The per-step figures since `last` (`figures` in the report) and the
    /// snapshot to remember once they were delivered.
    pub fn figures(
        &self,
        last: &crate::figures::Snapshot,
    ) -> (serde_json::Value, crate::figures::Snapshot) {
        self.steps.since(last, self.traffic.fallback_counts())
    }

    /// The platform's series, then the declared families.
    pub fn encode(&self) -> String {
        use prometheus_client::encoding::text::{encode_eof, encode_registry};
        let mut text = String::new();
        // Writing into a String cannot fail.
        let _ = encode_registry(&mut text, &self.registry);
        let _ = encode_registry(&mut text, &self.process);
        self.families.encode(&mut text);
        let _ = encode_eof(&mut text);
        text
    }
}
