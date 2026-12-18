//! The generations the active revision's datasources serve: series per
//! datasource and content (last verified, age, failures) and, for
//! pipelines, `meta.sources` and `meta.release`.

use std::sync::{Arc, PoisonError, RwLock};
use std::time::SystemTime;

use arc_swap::ArcSwap;
use decyra_sdk::{Generation, Generations};
use prometheus_client::collector::Collector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;
use prometheus_client::metrics::gauge::ConstGauge;
use serde_json::{Map, Value, json};

type Served = Vec<(String, Arc<Generations>)>;

/// Entries with the most hits in the instance report.
const TOP_ENTRIES: usize = 50;

/// A gauge's value of a generation at a time (Unix seconds).
type Reading = fn(&Generation, f64) -> Option<f64>;

/// The release that runs: its id (when the release source names one),
/// digest and when it was activated.
#[derive(Debug, Clone)]
pub struct Release {
    pub id: Option<String>,
    pub digest: String,
    pub activated_at: SystemTime,
}

/// What the active revision serves; shared with the metrics collector.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    served: Arc<ArcSwap<Served>>,
    release: Arc<RwLock<Option<Release>>>,
    /// Release ids by digest, as the release source named them.
    names: Arc<RwLock<std::collections::HashMap<String, String>>>,
}

/// RFC 3339 in UTC, as scripts read it.
pub(crate) fn timestamp(at: SystemTime) -> Value {
    jiff::Timestamp::try_from(at).map_or(Value::Null, |t| Value::String(t.to_string()))
}

fn seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[allow(clippy::cast_precision_loss)] // counts stay far below 2^52
fn count(n: u64) -> f64 {
    n as f64
}

impl Sources {
    /// A new revision is active: its datasources and its release.
    pub fn publish(&self, served: Served, digest: &str) {
        self.served.store(Arc::new(served));
        let id = self.names.read().unwrap_or_else(PoisonError::into_inner);
        let release = Release {
            id: id.get(digest).cloned(),
            digest: digest.to_owned(),
            activated_at: SystemTime::now(),
        };
        *self.release.write().unwrap_or_else(PoisonError::into_inner) = Some(release);
    }

    /// The release source names the release of `digest` (also when it is
    /// already active, e.g. after a restart).
    pub fn name_release(&self, digest: &str, id: &str) {
        let mut names = self.names.write().unwrap_or_else(PoisonError::into_inner);
        names.insert(digest.to_owned(), id.to_owned());
        let mut release = self.release.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(active) = release.as_mut().filter(|r| r.digest == digest) {
            active.id = Some(id.to_owned());
        }
    }

    /// `meta.release`: `{id, digest, activatedAt}`, `null` before any.
    pub fn release_meta(&self) -> Value {
        let release = self.release.read().unwrap_or_else(PoisonError::into_inner);
        release.as_ref().map_or(
            Value::Null,
            |r| json!({"id": r.id, "digest": r.digest, "activatedAt": timestamp(r.activated_at)}),
        )
    }

    /// `meta.sources`: per datasource and content the served generation,
    /// when it became active and was last verified, and failed checks since.
    pub fn sources_meta(&self) -> Value {
        let served = self.served.load();
        let mut out = Map::new();
        for (name, generations) in served.iter() {
            let contents = generations.snapshot().into_iter().map(|(content, g)| {
                let entry = json!({
                    "generation": g.id.as_deref(),
                    "activatedAt": g.activated_at.map_or(Value::Null, timestamp),
                    "verifiedAt": g.verified_at.map_or(Value::Null, timestamp),
                    "failing": g.failing,
                });
                (content, entry)
            });
            out.insert(name.clone(), Value::Object(contents.collect()));
        }
        Value::Object(out)
    }

    fn each(&self, mut f: impl FnMut(&str, &str, &Generation)) {
        for (name, generations) in self.served.load().iter() {
            for (content, generation) in generations.snapshot() {
                f(name, &content, &generation);
            }
        }
    }
}

impl Collector for Sources {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), std::fmt::Error> {
        let now = seconds(SystemTime::now());
        let gauges: [(&str, &str, Reading); 3] = [
            (
                "source_verified_timestamp_seconds",
                "When a check last confirmed the served generation (Unix seconds)",
                |g, _| g.verified_at.map(seconds),
            ),
            (
                "source_generation_age_seconds",
                "Seconds since the served generation became active",
                |g, now| g.activated_at.map(|at| (now - seconds(at)).max(0.0)),
            ),
            (
                "source_failing",
                "Failed checks since the last good one",
                |g, _| Some(count(g.failing)),
            ),
        ];
        for (name, help, value) in gauges {
            let mut family = encoder.encode_descriptor(name, help, None, MetricType::Gauge)?;
            let mut result = Ok(());
            self.each(|datasource, content, g| {
                if let (Some(v), Ok(())) = (value(g, now), &result) {
                    let labels = [("datasource", datasource), ("content", content)];
                    result =
                        (family.encode_family(&labels)).and_then(|e| ConstGauge::new(v).encode(e));
                }
            });
            result?;
        }
        self.encode_failures(&mut encoder)?;
        self.encode_served(&mut encoder)
    }
}

impl Sources {
    /// One series per datasource and content naming the served generation
    /// (an info gauge: the value is always 1, the generation is a label).
    fn encode_served(&self, encoder: &mut DescriptorEncoder) -> Result<(), std::fmt::Error> {
        let mut family = encoder.encode_descriptor(
            "source_generation_info",
            "The generation a datasource serves, by datasource and content (always 1)",
            None,
            MetricType::Gauge,
        )?;
        let mut result = Ok(());
        self.each(|datasource, content, g| {
            if let (Some(id), Ok(())) = (g.id.as_deref(), &result) {
                let labels = [
                    ("datasource", datasource),
                    ("content", content),
                    ("generation", id),
                ];
                result = (family.encode_family(&labels)).and_then(|e| ConstGauge::new(1).encode(e));
            }
        });
        result
    }

    /// The `lists` part of the instance report: per datasource serving
    /// lists its generation, the hits per list and tenant since the start,
    /// and the entries with the most hits.
    pub fn lists_report(&self) -> Value {
        let mut sources = Vec::new();
        self.each(|datasource, content, g| {
            if content == "lists" {
                sources.push(json!({
                    "datasource": datasource,
                    "generation": g.id.as_deref(),
                    "activatedAt": g.activated_at.map_or(Value::Null, timestamp),
                    "failing": g.failing,
                }));
            }
        });
        let hits = decyra_sdk::hits::list_hits();
        let by_list: Vec<Value> = (hits.by_list().into_iter())
            .map(|c| {
                let last = timestamp(c.last);
                json!({"list": c.list, "tenant": c.of, "version": c.version, "hits": c.hits, "lastHitAt": last})
            })
            .collect();
        let (top, omitted) = hits.top_entries(TOP_ENTRIES);
        let top: Vec<Value> = (top.into_iter())
            .map(|c| {
                let (entry, key) = (c.of, c.shown);
                let last = timestamp(c.last);
                json!({"list": c.list, "entry": entry, "key": key, "version": c.version, "hits": c.hits, "lastHitAt": last})
            })
            .collect();
        json!({"sources": sources, "hits": by_list, "topEntries": top, "omittedEntries": omitted})
    }

    fn encode_failures(&self, encoder: &mut DescriptorEncoder) -> Result<(), std::fmt::Error> {
        let mut family = encoder.encode_descriptor(
            "source_failures",
            "Failed checks for a newer generation, by datasource and content",
            None,
            MetricType::Counter,
        )?;
        let mut result = Ok(());
        self.each(|datasource, content, g| {
            if result.is_ok() {
                let labels = [("datasource", datasource), ("content", content)];
                result = (family.encode_family(&labels))
                    .and_then(|e| ConstCounter::new(g.failures).encode(e));
            }
        });
        result
    }
}
