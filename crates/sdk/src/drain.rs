//! Work a module holds after the executions ended, e.g. buffered messages:
//! the processor asks every registered holder to finish it on shutdown.

use std::sync::{Mutex, OnceLock, PoisonError, Weak};
use std::time::Instant;

use async_trait::async_trait;

#[async_trait]
pub trait Drain: Send + Sync {
    /// Finishes held work, giving up at `until`.
    async fn drain(&self, until: Instant);
}

type Holders = Mutex<Vec<Weak<dyn Drain>>>;

fn holders() -> &'static Holders {
    static HOLDERS: OnceLock<Holders> = OnceLock::new();
    HOLDERS.get_or_init(Holders::default)
}

/// Registers `holder` for [`drain_all`]; dropped holders are skipped.
pub fn on_shutdown(holder: Weak<dyn Drain>) {
    let mut holders = holders().lock().unwrap_or_else(PoisonError::into_inner);
    holders.retain(|h| h.strong_count() > 0);
    holders.push(holder);
}

/// Asks every live holder in turn to finish its work until `until`.
pub async fn drain_all(until: Instant) {
    let live: Vec<_> = {
        let holders = holders().lock().unwrap_or_else(PoisonError::into_inner);
        holders.iter().filter_map(Weak::upgrade).collect()
    };
    for holder in live {
        holder.drain(until).await;
    }
}
