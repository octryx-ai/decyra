//! Hits of list checks (`list_match`): per list and tenant as the series
//! `decyra_list_hits_total{list, tenant}`, per entry only for the instance
//! report's top entries (an entry id never becomes a label), each with its
//! key in a display form the caller made safe to show, the time of its last
//! hit, and the version of each list seen last. Process-wide and bounded: what does not fit any
//! more is counted, not kept.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use prometheus_client::collector::Collector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;

/// Pairs (list and tenant, list and entry) followed at most, each.
const MAX_KEPT: usize = 10_000;

/// Hits of a pair and the time of the last one.
#[derive(Clone, Copy)]
struct Tally {
    hits: u64,
    last: SystemTime,
}

type Counts = Mutex<HashMap<(String, String), Tally>>;

/// The hits since the process started.
#[derive(Default)]
pub struct ListHits {
    lists: Counts,
    entries: Counts,
    /// The shown key per (list, entry id).
    shown: Mutex<HashMap<(String, String), String>>,
    /// The version of each list seen last, where the source names one.
    versions: Mutex<HashMap<String, String>>,
    /// Hits on pairs beyond `MAX_KEPT`, not kept.
    dropped: AtomicU64,
}

/// One counted pair with its hits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    pub list: String,
    /// The tenant (per list) or the entry id (per entry).
    pub of: String,
    pub hits: u64,
    /// When the last of these hits was counted.
    pub last: SystemTime,
    /// Per entry: its key as it may be shown.
    pub shown: Option<String>,
    /// The list's version seen last, if its source names one.
    pub version: Option<String>,
}

/// The process's list hits.
pub fn list_hits() -> &'static ListHits {
    static HITS: OnceLock<ListHits> = OnceLock::new();
    HITS.get_or_init(ListHits::default)
}

impl ListHits {
    /// A check hit `list` (in `version`, if known) for `tenant` (empty:
    /// none given) with the entries `ids`; `shown` gives an entry's key as
    /// reports may show it (asked once per entry).
    pub fn record<'a>(
        &self,
        list: &str,
        version: Option<&str>,
        tenant: &str,
        ids: impl IntoIterator<Item = &'a str>,
        shown: &dyn Fn(&str) -> String,
    ) {
        let now = SystemTime::now();
        self.add(&self.lists, list, tenant, now);
        if let Some(version) = version {
            let mut versions = self.versions.lock().unwrap_or_else(PoisonError::into_inner);
            if versions.contains_key(list) || versions.len() < MAX_KEPT {
                versions.insert(list.to_owned(), version.to_owned());
            }
        }
        for id in ids {
            if self.add(&self.entries, list, id, now) {
                let mut kept = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
                let key = (list.to_owned(), id.to_owned());
                kept.entry(key).or_insert_with(|| shown(id));
            }
        }
    }

    /// Counts a hit at `now`; whether the pair is kept.
    fn add(&self, counts: &Counts, list: &str, of: &str, now: SystemTime) -> bool {
        let mut counts = counts.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (list.to_owned(), of.to_owned());
        if let Some(tally) = counts.get_mut(&key) {
            tally.hits += 1;
            tally.last = tally.last.max(now);
        } else if counts.len() < MAX_KEPT {
            counts.insert(key, Tally { hits: 1, last: now });
        } else {
            self.dropped.fetch_add(1, Relaxed);
            return false;
        }
        true
    }

    /// Hits per list and tenant, sorted by list and tenant.
    pub fn by_list(&self) -> Vec<Count> {
        let all = sorted(&self.lists, |a, b| (&a.list, &a.of).cmp(&(&b.list, &b.of)));
        self.versioned(all)
    }

    /// `counts` with the version of their list.
    fn versioned(&self, mut counts: Vec<Count>) -> Vec<Count> {
        let versions = self.versions.lock().unwrap_or_else(PoisonError::into_inner);
        for count in &mut counts {
            count.version = versions.get(&count.list).cloned();
        }
        counts
    }

    /// The `n` entries with the most hits, and how many entries had hits
    /// but are not among them.
    pub fn top_entries(&self, n: usize) -> (Vec<Count>, usize) {
        let mut all = sorted(&self.entries, |a, b| {
            (b.hits, &a.list, &a.of).cmp(&(a.hits, &b.list, &b.of))
        });
        let omitted = all.len().saturating_sub(n);
        all.truncate(n);
        {
            let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            for count in &mut all {
                count.shown = shown.get(&(count.list.clone(), count.of.clone())).cloned();
            }
        }
        (self.versioned(all), omitted)
    }

    /// Hits on pairs that were not kept any more.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Relaxed)
    }
}

fn sorted(counts: &Counts, order: impl FnMut(&Count, &Count) -> std::cmp::Ordering) -> Vec<Count> {
    let counts = counts.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all: Vec<Count> = (counts.iter())
        .map(|((list, of), tally)| Count {
            list: list.clone(),
            of: of.clone(),
            hits: tally.hits,
            last: tally.last,
            shown: None,
            version: None,
        })
        .collect();
    all.sort_by(order);
    all
}

/// `decyra_list_hits_total{list, tenant}` from `list_hits()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListHitsCollector;

impl Collector for ListHitsCollector {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), std::fmt::Error> {
        let mut family = encoder.encode_descriptor(
            "list_hits",
            "Checks that hit a list, by list and tenant (empty: none given)",
            None,
            MetricType::Counter,
        )?;
        for count in list_hits().by_list() {
            let labels = [("list", count.list.as_str()), ("tenant", count.of.as_str())];
            ConstCounter::new(count.hits).encode(family.encode_family(&labels)?)?;
        }
        Ok(())
    }
}
