//! The standard process series (`process_*`, without the `decyra_` prefix):
//! start time everywhere; CPU, memory, threads and file descriptors where
//! `/proc` exists (Linux, where the server runs), like the reference
//! clients of Prometheus. Read at every scrape.

use std::time::SystemTime;

use prometheus_client::collector::Collector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;
use prometheus_client::metrics::gauge::ConstGauge;

/// Clock ticks per second of `/proc/<pid>/stat` (`USER_HZ`, fixed by the
/// kernel ABI on the architectures we run on).
const USER_HZ: f64 = 100.0;

#[derive(Debug)]
pub struct Process {
    started: f64,
}

impl Default for Process {
    fn default() -> Self {
        let started = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        Self { started }
    }
}

/// What `/proc` tells about this process, where it exists.
#[derive(Debug, Default, PartialEq)]
struct Sample {
    cpu_seconds: Option<f64>,
    resident_bytes: Option<f64>,
    virtual_bytes: Option<f64>,
    threads: Option<f64>,
    open_fds: Option<f64>,
    max_fds: Option<f64>,
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// `utime` and `stime`: fields 14 and 15, counted after the command name.
pub fn cpu_seconds(stat: &str) -> Option<f64> {
    let rest = stat.get(stat.rfind(')')? + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let ticks = |i: usize| fields.get(i)?.parse::<f64>().ok();
    Some((ticks(11)? + ticks(12)?) / USER_HZ)
}

/// A `Key:   value kB` line of `/proc/<pid>/status`, in bytes (or plain).
pub fn status_value(status: &str, key: &str) -> Option<f64> {
    let line = status.lines().find(|l| l.starts_with(key))?;
    let mut parts = line.get(key.len()..)?.split_whitespace();
    let value: f64 = parts.next()?.parse().ok()?;
    Some(if parts.next() == Some("kB") {
        value * 1024.0
    } else {
        value
    })
}

/// The soft limit of `Max open files` in `/proc/<pid>/limits`.
pub fn max_fds(limits: &str) -> Option<f64> {
    let line = limits.lines().find(|l| l.starts_with("Max open files"))?;
    line.get("Max open files".len()..)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[allow(clippy::cast_precision_loss)] // descriptors stay far below 2^52
fn sample() -> Sample {
    let status = read("/proc/self/status").unwrap_or_default();
    let open_fds = std::fs::read_dir("/proc/self/fd")
        .ok()
        .map(|entries| entries.count() as f64);
    Sample {
        cpu_seconds: read("/proc/self/stat").as_deref().and_then(cpu_seconds),
        resident_bytes: status_value(&status, "VmRSS:"),
        virtual_bytes: status_value(&status, "VmSize:"),
        threads: status_value(&status, "Threads:"),
        open_fds,
        max_fds: read("/proc/self/limits").as_deref().and_then(max_fds),
    }
}

/// The gauges with their help text; absent values are left out.
fn gauges(started: f64, s: &Sample) -> [(&'static str, &'static str, Option<f64>); 6] {
    [
        (
            "start_time_seconds",
            "Start time of the process since the Unix epoch in seconds",
            Some(started),
        ),
        (
            "resident_memory_bytes",
            "Resident memory size in bytes",
            s.resident_bytes,
        ),
        (
            "virtual_memory_bytes",
            "Virtual memory size in bytes",
            s.virtual_bytes,
        ),
        ("threads", "Number of OS threads in the process", s.threads),
        ("open_fds", "Number of open file descriptors", s.open_fds),
        (
            "max_fds",
            "Maximum number of open file descriptors",
            s.max_fds,
        ),
    ]
}

impl Collector for Process {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), std::fmt::Error> {
        let s = sample();
        if let Some(cpu) = s.cpu_seconds {
            let help = "Total user and system CPU time spent in seconds";
            let kind = MetricType::Counter;
            let family = encoder.encode_descriptor("process_cpu_seconds", help, None, kind)?;
            ConstCounter::new(cpu).encode(family)?;
        }
        for (name, help, value) in gauges(self.started, &s) {
            if let Some(value) = value {
                let name = format!("process_{name}");
                let family = encoder.encode_descriptor(&name, help, None, MetricType::Gauge)?;
                ConstGauge::new(value).encode(family)?;
            }
        }
        Ok(())
    }
}
