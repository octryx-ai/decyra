//! Business counts and gauges of `metric` nodes: registered once, their
//! label sets bounded per revision.

use std::sync::PoisonError;

use prometheus_client::registry::Registry;

use super::node_times::NodeTimes;
use super::{BusinessCounts, BusinessGauges, Metrics};

/// The counts and gauges of `metric` nodes.
pub(super) fn register_business(r: &mut Registry, counts: BusinessCounts, gauges: BusinessGauges) {
    r.register("business", "Business counts of metric nodes", counts);
    r.register(
        "business_value",
        "Business gauges of metric nodes (kind: gauge)",
        gauges,
    );
}

/// Distinct label sets of business counts; more would flood Prometheus.
const MAX_BUSINESS: usize = 10_000;

impl NodeTimes {
    /// The full label set, or `None` beyond `MAX_BUSINESS` distinct ones.
    pub(super) fn label_set(
        &self,
        pipeline: &str,
        metric: &str,
        labels: &[(String, String)],
    ) -> Option<Vec<(String, String)>> {
        let mut set = vec![
            ("metric".to_owned(), metric.to_owned()),
            ("pipeline".to_owned(), pipeline.to_owned()),
        ];
        set.extend(labels.iter().cloned());
        let mut seen = self
            .business_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !seen.contains(&set) {
            if seen.len() >= MAX_BUSINESS {
                tracing::warn!(metric, "too many label sets; value dropped");
                return None;
            }
            seen.insert(set.clone());
        }
        Some(set)
    }
}

impl Metrics {
    /// A new revision starts with a fresh budget of label sets: the series
    /// of the previous one go (their counters restart at zero).
    pub fn reset_business(&self) {
        self.business_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.business.clear();
        self.business_gauges.clear();
    }
}
