//! Generations of a datasource's contents: which verified generation each
//! content serves, since when, when it was last confirmed (also unchanged)
//! and how often getting a newer one failed. A datasource offers this as
//! `Connection::generations`; the processor shows it as series and in
//! `meta.sources`. Every change of a served generation moves the process's
//! generation epoch, which ends per-generation memos (`memo`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

static EPOCH: AtomicU64 = AtomicU64::new(0);

/// Moves whenever a datasource of this process serves another generation.
pub fn generation_epoch() -> u64 {
    EPOCH.load(Ordering::Acquire)
}

/// One content's state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Generation {
    /// The served generation (a digest or number the producer gave).
    pub id: Option<Arc<str>>,
    /// When the served generation was first verified.
    pub activated_at: Option<SystemTime>,
    /// When a check last confirmed it, unchanged or new.
    pub verified_at: Option<SystemTime>,
    /// Failed checks so far.
    pub failures: u64,
    /// Failed checks since the last good one.
    pub failing: u64,
}

/// The generations of one datasource by content (e.g. `rules`).
#[derive(Debug, Default)]
pub struct Generations(Mutex<BTreeMap<String, Generation>>);

impl Generations {
    /// A check confirmed `id` as the served generation of `content`.
    pub fn verified(&self, content: &str, id: &str) {
        let now = SystemTime::now();
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = all.entry(content.to_owned()).or_default();
        if entry.id.as_deref() != Some(id) {
            entry.id = Some(Arc::from(id));
            entry.activated_at = Some(now);
            EPOCH.fetch_add(1, Ordering::AcqRel);
        }
        entry.verified_at = Some(now);
        entry.failing = 0;
    }

    /// A check found the served generation of `content` unchanged.
    pub fn confirmed(&self, content: &str) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = all.get_mut(content).filter(|e| e.id.is_some()) {
            entry.verified_at = Some(SystemTime::now());
            entry.failing = 0;
        }
    }

    /// A check of `content` failed; the served generation stays.
    pub fn failed(&self, content: &str) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = all.entry(content.to_owned()).or_default();
        entry.failures += 1;
        entry.failing += 1;
    }

    /// Every content's state, by content.
    pub fn snapshot(&self) -> Vec<(String, Generation)> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}
