//! An HTTP entrypoint's own pool for the part after `respond`
//! (`background: {workers, queue}`): a request takes a place before
//! anything runs — `workers` parts run at once, up to `queue` more wait in
//! memory for a worker of this pool. Only when every place is taken is the
//! request shed (`dropped{reason="full"}`), like the global limit. Waiting
//! parts start in no guaranteed order; the time after the response
//! (`backgroundTimeoutMs`) counts from the start, not from the wait.
//! `backgroundRef` shares another entrypoint's pool.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use decyra_engine::Background;
use decyra_model::Bundle;
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use prometheus_client::registry::Registry;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::task::TaskTracker;
use tracing::warn;

use crate::traffic::Entrypoint;

/// `reason`: `full` (every place taken, the request was shed) or
/// `shutdown` (still waiting when the shutdown grace period ended).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Dropped {
    pub entrypoint: String,
    pub reason: &'static str,
}

/// The pools' series, by the entrypoint that declares the pool.
#[derive(Debug, Clone)]
pub struct PoolMetrics {
    depth: Family<Entrypoint, Gauge>,
    wait: Family<Entrypoint, Histogram>,
    dropped: Family<Dropped, Counter>,
    /// The pools seen, to count what still waits at shutdown.
    names: Arc<Mutex<BTreeSet<String>>>,
}

fn wait_histogram() -> Histogram {
    // 1 ms .. ~33 s
    Histogram::new(exponential_buckets(0.001, 2.0, 16))
}

impl Default for PoolMetrics {
    fn default() -> Self {
        Self {
            depth: Family::default(),
            wait: Family::new_with_constructor(wait_histogram as fn() -> Histogram),
            dropped: Family::default(),
            names: Arc::default(),
        }
    }
}

impl PoolMetrics {
    pub fn register(&self, registry: &mut Registry) {
        registry.register(
            "background_queue_depth",
            "Background parts waiting for a worker of their entrypoint's pool",
            self.depth.clone(),
        );
        registry.register(
            "background_wait_seconds",
            "Time a background part waited for a worker of its entrypoint's pool",
            self.wait.clone(),
        );
        registry.register(
            "background_dropped",
            "Requests or waiting background parts an entrypoint's pool dropped (full, shutdown)",
            self.dropped.clone(),
        );
    }

    fn drop_one(&self, entrypoint: &str, reason: &'static str, by: u64) {
        let labels = Dropped {
            entrypoint: entrypoint.to_owned(),
            reason,
        };
        self.dropped.get_or_create(&labels).inc_by(by);
    }

    fn depth(&self, entrypoint: &str) -> Gauge {
        let labels = label(entrypoint);
        self.depth.get_or_create(&labels).clone()
    }

    /// Counts the parts still waiting as dropped (`shutdown`): the grace
    /// period is over and the process ends without running them.
    pub fn abandon(&self) {
        let names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        for name in names.iter() {
            let waiting = u64::try_from(self.depth(name).get()).unwrap_or_default();
            if waiting > 0 {
                warn!(entrypoint = %name, waiting, "shutdown: waiting background parts dropped");
                self.drop_one(name, "shutdown", waiting);
            }
        }
    }
}

fn label(entrypoint: &str) -> Entrypoint {
    Entrypoint {
        entrypoint: entrypoint.to_owned(),
    }
}

pub struct Pool {
    /// The entrypoint that declares it (the metrics label).
    name: String,
    /// Places for running and waiting parts: `workers + queue`.
    places: Arc<Semaphore>,
    workers: Arc<Semaphore>,
    metrics: PoolMetrics,
}

impl Pool {
    fn new(name: &str, spec: decyra_model::entrypoint::BackgroundPool, m: &PoolMetrics) -> Self {
        let (workers, queue) = (spec.workers as usize, spec.queue as usize);
        (m.names.lock().unwrap_or_else(PoisonError::into_inner)).insert(name.to_owned());
        Self {
            name: name.to_owned(),
            places: Arc::new(Semaphore::new(workers + queue)),
            workers: Arc::new(Semaphore::new(workers)),
            metrics: m.clone(),
        }
    }

    /// A place for one background part, or `None` (counted) when full.
    pub fn reserve(self: &Arc<Self>) -> Option<Place> {
        let Ok(place) = Arc::clone(&self.places).try_acquire_owned() else {
            self.metrics.drop_one(&self.name, "full", 1);
            return None;
        };
        Some(Place {
            pool: Arc::clone(self),
            place,
        })
    }
}

/// A taken place of a pool, held until its background part is done.
pub struct Place {
    pool: Arc<Pool>,
    place: OwnedSemaphorePermit,
}

impl Place {
    /// Waits (tracked, so shutdown waits too) for a worker, then runs
    /// `background` of `pipeline`.
    pub fn spawn(self, tasks: &TaskTracker, pipeline: String, background: Background) {
        let waiting = Waiting::enter(self.pool.metrics.depth(&self.pool.name));
        tasks.spawn(async move {
            let Self { pool, place } = self;
            // The semaphore is never closed.
            let Ok(worker) = Arc::clone(&pool.workers).acquire_owned().await else {
                return;
            };
            let waited = waiting.leave();
            (pool.metrics.wait.get_or_create(&label(&pool.name))).observe(waited.as_secs_f64());
            if let Err(error) = background.run().await {
                warn!(pipeline = %pipeline, %error, "background part failed");
            }
            drop((worker, place));
        });
    }
}

/// One part in the queue depth until it leaves (or is dropped).
struct Waiting(Gauge, Instant);

impl Waiting {
    fn enter(depth: Gauge) -> Self {
        depth.inc();
        Self(depth, Instant::now())
    }

    fn leave(self) -> Duration {
        self.1.elapsed()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.dec();
    }
}

/// The pools of the bundle's entrypoints: their own, and the one each
/// `backgroundRef` shares (both checked when the bundle loads).
pub(crate) fn pools(bundle: &Bundle, metrics: &PoolMetrics) -> HashMap<String, Arc<Pool>> {
    let mut pools: HashMap<String, Arc<Pool>> = (bundle.entrypoints.iter())
        .filter_map(|(name, e)| Some((name, e.spec.background?)))
        .map(|(name, spec)| (name.clone(), Arc::new(Pool::new(name, spec, metrics))))
        .collect();
    let shared: Vec<_> = (bundle.entrypoints.iter())
        .filter_map(|(name, e)| Some((name.clone(), pools.get(e.spec.background_ref.as_ref()?)?)))
        .map(|(name, pool)| (name, Arc::clone(pool)))
        .collect();
    pools.extend(shared);
    pools
}
