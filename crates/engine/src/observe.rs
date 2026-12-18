//! Traceability: every node that finishes is reported with its wall time,
//! in the response part, in the background part and on failure, so the host
//! can show at any time where a pipeline spends its time.

use std::time::Duration;

/// Receives every finished node of every execution.
pub trait NodeObserver: Send + Sync {
    /// `ok` is false when the node failed and no `onError` took over.
    fn node_done(&self, pipeline: &str, node: &str, took: Duration, ok: bool);

    /// The node failed and its `onError` (`fallback` or `skip`) took over;
    /// `node_done` follows with `ok` true.
    fn node_recovered(&self, _pipeline: &str, _node: &str) {}

    /// The CPU time the node's polls took (only with `set_node_cpu(true)`).
    fn node_cpu(&self, _pipeline: &str, _node: &str, _cpu: Duration) {}

    /// A business count from a `metric` node: `value` added to the counter
    /// `metric` with these labels.
    fn count(&self, _pipeline: &str, _metric: &str, _labels: &[(String, String)], _value: f64) {}

    /// A business gauge from a `metric` node with `kind: gauge`: the value
    /// of `metric` with these labels is now `value`.
    fn gauge(&self, _pipeline: &str, _metric: &str, _labels: &[(String, String)], _value: f64) {}

    /// A write to a family the bundle declares: a counter adds `value`, a
    /// gauge sets it, a histogram observes it. `labels` are all declared
    /// labels, in declared order.
    fn record(&self, _family: &str, _labels: &[(String, String)], _value: f64) {}

    /// The end of a `replaceGauges` scope: the gauge family keeps exactly
    /// the series in `kept` (none when empty).
    fn replace(&self, _family: &str, _kept: &std::collections::HashSet<crate::Series>) {}
}
