//! Traffic series per entrypoint: requests being worked on (what an
//! autoscaler reads), fallback answers with their reason, requests the
//! listener cap refused and the entrypoints' own background pools. Also
//! the count of entrypoint requests in progress on the request port, which
//! `maxParallel` of the `Listener` caps.

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Entrypoint {
    pub entrypoint: String,
}

/// `reason`: `not_json` (body is no JSON), `invalid_input` (schema, input
/// contract or no tenant), `failed` (the pipeline failed), `timeout`,
/// `busy` (shed: every continuation slot was taken, nothing ran).
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct Fallback {
    pub entrypoint: String,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct Traffic {
    pub in_flight: Family<Entrypoint, Gauge>,
    pub fallbacks: Family<Fallback, Counter>,
    /// The same counts, readable for the instance report.
    answered: Arc<Mutex<crate::figures::Fallbacks>>,
    /// Requests refused because `maxParallel` were in progress.
    pub refused: Family<Entrypoint, Counter>,
    pub pools: crate::pool::PoolMetrics,
    /// Entrypoint requests in progress on the request port.
    port: Arc<AtomicUsize>,
}

/// One entrypoint request in progress on the request port until dropped.
pub struct OnPort(Arc<AtomicUsize>);

impl Drop for OnPort {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Counts a request as in flight until dropped.
pub struct InFlight(Gauge);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.dec();
    }
}

impl Traffic {
    pub fn register(&self, registry: &mut Registry) {
        registry.register(
            "requests_in_flight",
            "Requests an entrypoint is working on until its answer, by entrypoint",
            self.in_flight.clone(),
        );
        registry.register(
            "fallbacks",
            "Fallback answers by entrypoint and reason (not_json, invalid_input, failed, timeout, busy)",
            self.fallbacks.clone(),
        );
        registry.register(
            "listener_refused",
            "Requests refused at once because maxParallel requests were in progress, by entrypoint",
            self.refused.clone(),
        );
        self.pools.register(registry);
    }

    /// One more request of `entrypoint` in progress on the port; `None`
    /// (counted) when `cap` are already.
    pub fn on_port(&self, entrypoint: &str, cap: Option<usize>) -> Option<OnPort> {
        let before = self.port.fetch_add(1, Ordering::AcqRel);
        let held = OnPort(Arc::clone(&self.port));
        if cap.is_some_and(|cap| before >= cap) {
            let labels = Entrypoint {
                entrypoint: entrypoint.to_owned(),
            };
            self.refused.get_or_create(&labels).inc();
            return None;
        }
        Some(held)
    }

    /// `entrypoint` works on one more request until the guard is dropped.
    pub fn enter(&self, entrypoint: &str) -> InFlight {
        let labels = Entrypoint {
            entrypoint: entrypoint.to_owned(),
        };
        let gauge = self.in_flight.get_or_create(&labels).clone();
        gauge.inc();
        InFlight(gauge)
    }

    pub fn fell_back(&self, entrypoint: &str, reason: &'static str) {
        let labels = Fallback {
            entrypoint: entrypoint.to_owned(),
            reason,
        };
        self.fallbacks.get_or_create(&labels).inc();
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        *answered.entry((labels.entrypoint, reason)).or_default() += 1;
    }

    /// Fallback answers so far by entrypoint and reason.
    pub fn fallback_counts(&self) -> crate::figures::Fallbacks {
        (self.answered.lock().unwrap_or_else(PoisonError::into_inner)).clone()
    }
}
