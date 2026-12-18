//! `decyra_node_cpu_seconds_total{pipeline, node}`: the CPU time each node
//! spent on its threads (`DECYRA_NODE_CPU=true`, engine `set_node_cpu`).
//! Together with the process CPU it shows how much of a request's CPU the
//! nodes take and how much the rest (HTTP, JSON, scheduling, background
//! senders). Counters, no histograms: one series per node.

use std::sync::LazyLock;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::registry::Registry;

use crate::metrics::Node;

type Seconds = Family<Node, Counter<f64, AtomicU64>>;

static CPU: LazyLock<Seconds> = LazyLock::new(Seconds::default);

/// The operational series: the dependency calls of the modules
/// (`decyra_sdk::ops`) and the node CPU times.
pub(crate) fn register_operational(registry: &mut Registry) {
    decyra_sdk::ops::register_ops(registry);
    registry.register(
        "node_cpu_seconds",
        "CPU time of each node by pipeline (DECYRA_NODE_CPU=true)",
        CPU.clone(),
    );
}

/// Adds `cpu` to the node's series; answers its labels for reuse.
pub(crate) fn record(pipeline: &str, node: &str, cpu: Duration) -> Node {
    let labels = Node {
        pipeline: pipeline.to_owned(),
        node: node.to_owned(),
    };
    CPU.get_or_create(&labels).inc_by(cpu.as_secs_f64());
    labels
}
