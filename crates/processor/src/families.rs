//! Metric families the bundle declares (`kind: Metrics`), exposed under
//! exactly their names next to the platform's `decyra_*` series.
//!
//! A revision prepares its families when it is built; they appear on
//! `/metrics` once it is activated. A family the next revision declares
//! identically keeps its series; a changed declaration (kind, help, labels,
//! buckets) starts the family anew, empty; a family the next revision no
//! longer declares disappears. Writes of an older revision still running go
//! to its own families, which are no longer shown.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use decyra_model::Bundle;
use decyra_model::metrics::{Family as Spec, FamilyKind};
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::{Family, MetricConstructor};
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::Registry;

type Labels = Vec<(String, String)>;
type F64 = std::sync::atomic::AtomicU64;

/// Builds each series of a histogram family with the declared buckets.
#[derive(Debug, Clone)]
struct Buckets(Arc<[f64]>);

impl MetricConstructor<Histogram> for Buckets {
    fn new_metric(&self) -> Histogram {
        Histogram::new(self.0.iter().copied())
    }
}

#[derive(Debug, Clone)]
enum Series {
    Counter(Family<Labels, Counter<f64, F64>>),
    Gauge(Family<Labels, Gauge<f64, F64>>),
    Histogram(Family<Labels, Histogram, Buckets>),
}

/// One declared family: its declaration, its series and the label sets
/// written so far (at most `MAX_SERIES`).
pub struct Declared {
    name: String,
    spec: Spec,
    series: Series,
    seen: Mutex<HashSet<Labels>>,
}

/// Distinct label sets per family; more would flood Prometheus.
const MAX_SERIES: usize = 10_000;

impl Declared {
    fn new(name: &str, spec: &Spec) -> Self {
        let series = match spec.kind {
            FamilyKind::Counter => Series::Counter(Family::default()),
            FamilyKind::Gauge => Series::Gauge(Family::default()),
            FamilyKind::Histogram => Series::Histogram(Family::new_with_constructor(Buckets(
                spec.buckets.clone().into(),
            ))),
        };
        Self {
            name: name.to_owned(),
            spec: spec.clone(),
            series,
            seen: Mutex::default(),
        }
    }

    /// Adds, sets or observes `value` for the series `labels`.
    pub fn record(&self, labels: &Labels, value: f64) {
        {
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            if !seen.contains(labels) {
                if seen.len() >= MAX_SERIES {
                    tracing::warn!(family = %self.name, "too many label sets; value dropped");
                    return;
                }
                seen.insert(labels.clone());
            }
        }
        match &self.series {
            Series::Counter(f) => {
                f.get_or_create(labels).inc_by(value);
            }
            Series::Gauge(f) => {
                f.get_or_create(labels).set(value);
            }
            Series::Histogram(f) => f.get_or_create(labels).observe(value),
        }
    }

    /// A gauge keeps the series in `kept` and drops every other.
    pub fn replace(&self, kept: &HashSet<Labels>) {
        let Series::Gauge(family) = &self.series else {
            return;
        };
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|labels| {
            let keep = kept.contains(labels);
            if !keep {
                family.remove(labels);
            }
            keep
        });
    }

    fn register(&self, registry: &mut Registry) {
        // The registry adds a period to the help text and `_total` to a counter.
        let help = self.spec.help.strip_suffix('.').unwrap_or(&self.spec.help);
        let name = self.spec.base(&self.name);
        match &self.series {
            Series::Counter(f) => registry.register(name, help, f.clone()),
            Series::Gauge(f) => registry.register(name, help, f.clone()),
            Series::Histogram(f) => registry.register(name, help, f.clone()),
        }
    }
}

/// The families of one revision, by name.
#[derive(Default)]
pub struct Prepared(BTreeMap<String, Arc<Declared>>);

impl Prepared {
    pub fn get(&self, name: &str) -> Option<&Arc<Declared>> {
        self.0.get(name)
    }
}

/// The families shown on `/metrics`: those of the active revision.
#[derive(Default)]
pub struct Families {
    active: RwLock<Arc<Prepared>>,
}

impl Families {
    /// The families of `bundle`; one declared exactly as an active one is
    /// that one, with its series.
    pub fn prepare(&self, bundle: &Bundle) -> Arc<Prepared> {
        let active = self.active();
        let declared = bundle.metrics.values().flat_map(|m| &m.spec.families);
        let families = declared
            .map(|(name, spec)| {
                let same = active.get(name).filter(|d| d.spec == *spec).cloned();
                let family = same.unwrap_or_else(|| Arc::new(Declared::new(name, spec)));
                (name.clone(), family)
            })
            .collect();
        Arc::new(Prepared(families))
    }

    /// Shows the families of the revision being activated.
    pub fn publish(&self, prepared: &Arc<Prepared>) {
        *self.active.write().unwrap_or_else(PoisonError::into_inner) = Arc::clone(prepared);
    }

    /// The active families in the text format, without `# EOF`.
    pub fn encode(&self, text: &mut String) {
        let mut registry = Registry::default();
        for family in self.active().0.values() {
            family.register(&mut registry);
        }
        // Writing into a String cannot fail.
        let _ = prometheus_client::encoding::text::encode_registry(text, &registry);
    }

    fn active(&self) -> Arc<Prepared> {
        Arc::clone(&self.active.read().unwrap_or_else(PoisonError::into_inner))
    }
}
