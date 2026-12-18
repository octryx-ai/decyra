//! `decyra_script_logs_total{level}`: lines scripts wrote with `log_info`,
//! `log_warn` and `log_error`, read from the script engine's counts at
//! every scrape.

use prometheus_client::collector::Collector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;

#[derive(Debug)]
pub struct ScriptLogs;

impl Collector for ScriptLogs {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), std::fmt::Error> {
        let mut family = encoder.encode_descriptor(
            "script_logs",
            "Lines logged by scripts, by level",
            None,
            MetricType::Counter,
        )?;
        for (level, lines) in decyra_sdk::script_log_counts() {
            let labels = [("level", level)];
            ConstCounter::new(lines).encode(family.encode_family(&labels)?)?;
        }
        Ok(())
    }
}
