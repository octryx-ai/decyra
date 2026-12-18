//! The observer of a revision's steps: node times and failures (with the
//! revision's labels), step figures, statistics and business counts.

use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::histogram::Histogram;

use super::{BusinessCounts, BusinessGauges, Node, SeenLabels};

/// Records every finished node into the node metrics, and business counts.
pub struct NodeTimes {
    pub(super) nodes: Family<crate::node_labels::NodeIn, Histogram>,
    pub(super) failures: Family<crate::node_labels::NodeIn, Counter>,
    pub(super) labels: std::sync::Arc<crate::node_labels::NodeLabels>,
    pub(super) business: BusinessCounts,
    pub(super) business_gauges: BusinessGauges,
    pub(super) business_seen: SeenLabels,
    pub(super) steps: std::sync::Arc<crate::figures::StepFigures>,
    pub(super) stats: Option<std::sync::Arc<crate::stats::StatsSink>>,
    /// The declared families of the revision.
    pub(super) families: std::sync::Arc<crate::families::Prepared>,
}

impl decyra_engine::NodeObserver for NodeTimes {
    fn node_done(&self, pipeline: &str, node: &str, took: std::time::Duration, ok: bool) {
        let labels = Node {
            pipeline: pipeline.to_owned(),
            node: node.to_owned(),
        };
        let full = self.labels.of_node(pipeline, node);
        if crate::node_buckets::on() {
            self.nodes.get_or_create(&full).observe(took.as_secs_f64());
        }
        if !ok {
            self.failures.get_or_create(&full).inc();
        }
        self.steps.done(&labels, took, ok);
        if let Some(stats) = &self.stats {
            stats.record(pipeline, node, took, ok);
        }
    }

    fn node_cpu(&self, pipeline: &str, node: &str, cpu: std::time::Duration) {
        let labels = crate::node_cpu::record(pipeline, node, cpu);
        self.steps.cpu(&labels, cpu);
    }

    fn node_recovered(&self, pipeline: &str, node: &str) {
        let labels = Node {
            pipeline: pipeline.to_owned(),
            node: node.to_owned(),
        };
        self.steps.recovered(&labels);
    }

    fn count(&self, pipeline: &str, metric: &str, labels: &[(String, String)], value: f64) {
        if let Some(set) = self.label_set(pipeline, metric, labels) {
            self.business.get_or_create(&set).inc_by(value);
        }
    }

    fn gauge(&self, pipeline: &str, metric: &str, labels: &[(String, String)], value: f64) {
        if let Some(set) = self.label_set(pipeline, metric, labels) {
            self.business_gauges.get_or_create(&set).set(value);
        }
    }

    fn record(&self, family: &str, labels: &[(String, String)], value: f64) {
        if let Some(family) = self.families.get(family) {
            family.record(&labels.to_vec(), value);
        }
    }

    fn replace(&self, family: &str, kept: &std::collections::HashSet<decyra_engine::Series>) {
        if let Some(family) = self.families.get(family) {
            family.replace(kept);
        }
    }
}
