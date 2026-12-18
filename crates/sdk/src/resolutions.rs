//! Function resolutions kept between runs of a script or expression: what
//! a call in an AST resolves to is fixed for the revision's engine, so the
//! next run of the same AST reuses it instead of searching every function
//! package again. One cache serves one run at a time; a run nested in
//! another run of the same AST takes a further cache.
//!
//! The caches live per thread, without a lock: a shared pool behind one
//! mutex, taken twice per evaluation (a few hundred times per request), had
//! the worker threads wait on each other — 10 % of the busy time with 8
//! threads, CPU per request rising by about 15 % with every doubling of
//! the threads. Tokio's workers are
//! long-lived threads, so each keeps its warm caches; the caches of a
//! dropped engine (an old revision) go at the thread's next evaluation.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use rhai::{AST, ResolutionCache};
use rustc_hash::FxHashMap;

/// Cached ASTs per thread before its pool starts over (ASTs compiled at
/// run time, e.g. by a module, and engines of old revisions would otherwise
/// add entries without end).
const MAX_ASTS: usize = 8192;

/// The caches of one engine (`Scripts`).
pub(crate) struct Resolutions {
    /// Unique per engine: a new revision's engine never meets the caches
    /// of an old one, even at the same addresses.
    engine: u64,
}

impl Default for Resolutions {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            engine: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

/// Engines dropped so far (a revision replaced): every thread removes
/// their caches at its next evaluation, so an old revision's functions and
/// memo are not kept alive by idle caches.
static DROPPED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// How many engines were dropped; a thread compares it with what it saw.
static DROPS: AtomicUsize = AtomicUsize::new(0);

impl Drop for Resolutions {
    fn drop(&mut self) {
        let mut dropped = DROPPED.lock().unwrap_or_else(PoisonError::into_inner);
        dropped.push(self.engine);
        DROPS.store(dropped.len(), Ordering::Release);
    }
}

/// Removes the caches of dropped engines from this thread's pool, when an
/// engine was dropped since the thread last looked (one atomic load else).
fn purge(pool: &mut Pool) {
    let drops = DROPS.load(Ordering::Acquire);
    if drops == pool.seen {
        return;
    }
    let dropped = DROPPED.lock().unwrap_or_else(PoisonError::into_inner);
    let gone = &dropped[pool.seen.min(dropped.len())..];
    pool.caches.retain(|(engine, _), _| !gone.contains(engine));
    pool.seen = dropped.len();
}

#[derive(Default)]
struct Pool {
    caches: FxHashMap<(u64, usize), Vec<ResolutionCache>>,
    /// The number of dropped engines this pool has purged.
    seen: usize,
}

thread_local! {
    /// Spare caches by engine and AST address. An AST at a reused address
    /// is not mistaken for the old one: the cache keeps the old AST's
    /// functions and starts over when they differ (`ResolutionCache`).
    static POOL: RefCell<Pool> = RefCell::new(Pool::default());
}

impl Resolutions {
    pub(crate) fn take(&self, ast: &AST) -> ResolutionCache {
        let key = (self.engine, address(ast));
        POOL.with_borrow_mut(|pool| {
            purge(pool);
            pool.caches.get_mut(&key).and_then(Vec::pop)
        })
        .unwrap_or_default()
    }

    pub(crate) fn put(&self, ast: &AST, cache: ResolutionCache) {
        let key = (self.engine, address(ast));
        POOL.with_borrow_mut(|pool| {
            purge(pool);
            if pool.caches.len() >= MAX_ASTS && !pool.caches.contains_key(&key) {
                pool.caches.clear();
            }
            pool.caches.entry(key).or_default().push(cache);
        });
    }
}

fn address(ast: &AST) -> usize {
    std::ptr::from_ref(ast) as usize
}
