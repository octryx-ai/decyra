//! A block's `limits` and how a run's store enforces its memory.

use std::num::{NonZeroU32, NonZeroU64};

use serde::Deserialize;
use wasmtime::ResourceLimiter;

/// Table elements an instance may have: plenty for compiled languages,
/// small next to the memory limit.
const TABLE_ELEMENTS: usize = 100_000;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Limits {
    /// All linear memory of a run, in MB.
    #[serde(default = "default_memory")]
    memory_mb: NonZeroU32,
    /// Instructions of a run (wasmtime fuel); unlimited without.
    fuel: Option<NonZeroU64>,
    /// Wall time of a run in ms, within the node's deadline; only the
    /// deadline without.
    time_ms: Option<NonZeroU64>,
}

fn default_memory() -> NonZeroU32 {
    NonZeroU32::new(64).unwrap_or(NonZeroU32::MIN)
}

impl Limits {
    pub fn fuel(self) -> u64 {
        self.fuel.map_or(u64::MAX, NonZeroU64::get)
    }

    /// The earlier of `deadline` and the time limit from now.
    pub fn deadline(self, deadline: std::time::Instant) -> std::time::Instant {
        let limit = self
            .time_ms
            .map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms.get()));
        limit.map_or(deadline, |limit| limit.min(deadline))
    }
}

/// Why the host stopped a run.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Stop {
    #[error("deadline")]
    Deadline,
    #[error("memory limit ({0} MB)")]
    Memory(u32),
}

/// Grants linear memory up to the limit, counted over all memories.
pub(crate) struct Limiter {
    megabytes: u32,
    used: usize,
}

impl Limiter {
    pub fn new(limits: Limits) -> Self {
        Self {
            megabytes: limits.memory_mb.get(),
            used: 0,
        }
    }
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let used = self.used.saturating_sub(current) + desired;
        let max = usize::try_from(u64::from(self.megabytes) << 20).unwrap_or(usize::MAX);
        if used > max {
            return Err(Stop::Memory(self.megabytes).into());
        }
        self.used = used;
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= TABLE_ELEMENTS)
    }
}
