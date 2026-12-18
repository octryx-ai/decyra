//! The slow-request log (`DECYRA_SLOW_MS`): an answer that took longer
//! gets one log line (target `decyra::slow`) with its time, its trace id and
//! its five slowest steps with resource and section, so the cause of a slow
//! request shows without a trace backend. Off when not set.

use std::sync::OnceLock;
use std::time::Duration;

use serde_json::json;
use tracing::warn;

use crate::dispatch::Timing;
use crate::node_labels::NodeLabels;
use crate::runtime::Runtime;

/// Steps the line names.
const TOP: usize = 5;

static THRESHOLD: OnceLock<Option<Duration>> = OnceLock::new();

/// The threshold from `DECYRA_SLOW_MS`, checked at start.
pub fn from_env() -> Result<Option<Duration>, String> {
    let parsed = match std::env::var("DECYRA_SLOW_MS") {
        Err(_) => None,
        Ok(text) => {
            let ms: u64 = text
                .parse()
                .map_err(|_| format!("DECYRA_SLOW_MS: milliseconds, not '{text}'"))?;
            Some(Duration::from_millis(ms))
        }
    };
    Ok(*THRESHOLD.get_or_init(|| parsed))
}

/// Logs the answer when it took at least the threshold.
pub(crate) fn note(rt: &Runtime, pipeline: &str, timing: &Timing) {
    let Some(threshold) = THRESHOLD.get().copied().flatten() else {
        return;
    };
    if timing.total < threshold {
        return;
    }
    let labels = rt.current().map(|r| r.node_labels.clone());
    let steps = top(pipeline, &timing.nodes, labels.as_deref());
    let trace = crate::telemetry::trace_id(&tracing::Span::current()).unwrap_or_default();
    warn!(target: "decyra::slow", pipeline, total_ms = ms(timing.total), trace_id = %trace, %steps, "slow request");
}

/// The slowest steps, slowest first, with resource and section.
fn top(
    pipeline: &str,
    nodes: &[(String, Duration)],
    labels: Option<&NodeLabels>,
) -> serde_json::Value {
    let mut steps: Vec<&(String, Duration)> = nodes.iter().collect();
    steps.sort_by_key(|s| std::cmp::Reverse(s.1));
    let entry = |(node, took): &(String, Duration)| {
        let l = labels.map(|l| l.of_node(pipeline, node));
        let (resource, section) = l.map_or_else(Default::default, |l| (l.resource, l.section));
        json!({"step": node, "resource": resource, "section": section, "ms": ms(*took)})
    };
    steps.into_iter().take(TOP).map(entry).collect()
}

fn ms(took: Duration) -> f64 {
    (took.as_secs_f64() * 1e6).round() / 1e3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_five_slowest_steps_slowest_first() {
        let nodes: Vec<(String, Duration)> = (1..=7)
            .map(|i| (format!("s{i}"), Duration::from_micros(i * 100)))
            .collect();
        let top = top("p", &nodes, None);
        let names: Vec<&str> = top
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["step"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["s7", "s6", "s5", "s4", "s3"]);
        assert_eq!(top[0]["ms"], 0.7);
    }
}
