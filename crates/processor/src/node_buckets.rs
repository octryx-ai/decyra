//! How finely `decyra_node_seconds` measures (`DECYRA_NODE_HISTOGRAM`):
//! `fine` (default, 10 µs to ~5 s in steps of 2: 20 buckets, for finding the
//! slow node), `coarse` (10 µs to ~2.6 s in steps of 4: 10 buckets, half the
//! series of a pod with many nodes) or `off` (no node histograms; the
//! latency per pipeline and the failures per node stay).

use std::sync::OnceLock;

use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resolution {
    Fine,
    Coarse,
    Off,
}

/// The value of `DECYRA_NODE_HISTOGRAM`; an unknown one is an error.
pub fn from_env() -> Result<Resolution, String> {
    parse(std::env::var("DECYRA_NODE_HISTOGRAM").ok().as_deref())
}

/// The resolution `value` names (`None`: unset).
pub fn parse(value: Option<&str>) -> Result<Resolution, String> {
    match value {
        None | Some("fine") => Ok(Resolution::Fine),
        Some("coarse") => Ok(Resolution::Coarse),
        Some("off") => Ok(Resolution::Off),
        Some(other) => Err(format!(
            "DECYRA_NODE_HISTOGRAM: fine, coarse or off, not '{other}'"
        )),
    }
}

fn resolution() -> Resolution {
    static RESOLUTION: OnceLock<Resolution> = OnceLock::new();
    *RESOLUTION.get_or_init(|| from_env().unwrap_or(Resolution::Fine))
}

/// Whether node times are recorded at all.
pub fn on() -> bool {
    resolution() != Resolution::Off
}

/// The upper bounds node times are counted in; `None` when they are off.
pub fn active_bounds() -> Option<Vec<f64>> {
    on().then(|| bounds(resolution()).collect())
}

pub fn histogram() -> Histogram {
    Histogram::new(bounds(resolution()))
}

/// The upper bounds of the buckets.
pub fn bounds(resolution: Resolution) -> impl Iterator<Item = f64> {
    match resolution {
        Resolution::Coarse => exponential_buckets(0.000_01, 4.0, 10),
        _ => exponential_buckets(0.000_01, 2.0, 20),
    }
}
