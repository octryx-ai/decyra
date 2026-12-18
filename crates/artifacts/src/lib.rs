//! Large bundle files behind pointers (`decyra_model::pointer`): the
//! object store of the installation, a verified local cache that cannot
//! grow forever, and the conversion of a bundle for `decyra artifacts push`.
//!
//! `prepare` fetches what a bundle points to into the cache and holds a
//! lease; the loader then reads each object through `Resolve`, checked
//! again. Collection keeps the objects the caller names and, up to a size
//! bound, the most recently used others (they survive a restart).

mod cache;
pub mod push;
#[cfg(feature = "s3")]
mod s3;
mod store;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use decyra_model::{Pointer, Resolve};
use futures_util::StreamExt as _;

pub use cache::{Collected, Exclusive, Lease};
pub use store::{Store, StoreSettings};

use crate::cache::Cache;
use crate::store::Fetch;

/// Objects fetched at the same time.
const PARALLEL: usize = 4;

#[derive(Debug, Clone)]
pub struct Settings {
    /// `None`: pointers cannot be fetched, only read from the cache.
    pub store: Option<StoreSettings>,
    /// The local cache directory.
    pub cache: PathBuf,
    /// How long objects of drafts stay after their last use.
    pub keep_recent: Duration,
    /// The largest a compressed bundle file may unpack to.
    pub max_inflated: u64,
    /// How many bytes of objects no one names may stay in the cache,
    /// least recently used out first; 0 removes them at once.
    pub max_bytes: u64,
}

/// Why a pointed-to file is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The store does not hold it.
    Missing,
    /// The store's object differs from the pointer.
    Mismatch,
    /// The store could not be asked.
    Failed,
}

#[derive(Debug, Clone)]
pub struct Problem {
    /// Bundle path of the pointer file.
    pub path: String,
    pub kind: Kind,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", describe(.0))]
    Unavailable(Vec<Problem>),
    #[error("artifact cache: {0}")]
    Cache(#[from] std::io::Error),
}

fn describe(problems: &[Problem]) -> String {
    problems.iter().fold(String::new(), |mut out, p| {
        let sep = if out.is_empty() { "" } else { "; " };
        let _ = write!(out, "{sep}{}: {}", p.path, p.message);
        out
    })
}

/// A prepared bundle: its objects are in the cache while the lease lives
/// (none without pointers).
pub struct Prepared {
    pub lease: Option<Lease>,
    /// Objects fetched from the store for it.
    pub fetched: Vec<Pointer>,
}

pub struct Artifacts {
    settings: Option<StoreSettings>,
    store: tokio::sync::OnceCell<Store>,
    cache: Cache,
    recent: Mutex<HashMap<String, Instant>>,
    keep_recent: Duration,
    max_inflated: u64,
}

impl Artifacts {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings: settings.store,
            store: tokio::sync::OnceCell::new(),
            cache: Cache::new(settings.cache, settings.max_bytes),
            recent: Mutex::new(HashMap::new()),
            keep_recent: settings.keep_recent,
            max_inflated: settings.max_inflated,
        }
    }

    /// The configured store, opened on first use.
    pub async fn store(&self) -> Result<&Store, String> {
        let settings = self
            .settings
            .as_ref()
            .ok_or("no artifact store is configured (DECYRA_ARTIFACTS)")?;
        self.store.get_or_try_init(|| Store::open(settings)).await
    }

    /// A lease on the cache; `None` when it cannot be opened.
    pub async fn lease(&self) -> Option<Lease> {
        self.try_lease().await.ok()
    }

    async fn try_lease(&self) -> std::io::Result<Lease> {
        let cache = self.cache.clone();
        tokio::task::spawn_blocking(move || cache.shared())
            .await
            .map_err(std::io::Error::other)?
    }

    /// Fetches into the cache what the bundle at `root` points to and the
    /// cache lacks; `remember` keeps its objects for `keep_recent` (drafts).
    pub async fn prepare(&self, root: &Path, remember: bool) -> Result<Prepared, Error> {
        let dir = root.to_owned();
        let pointers = tokio::task::spawn_blocking(move || decyra_model::pointers_dir(&dir))
            .await
            .map_err(std::io::Error::other)??;
        if pointers.is_empty() {
            return Ok(Prepared {
                lease: None,
                fetched: Vec::new(),
            });
        }
        let lease = self.try_lease().await?;
        if remember {
            self.remember(pointers.values());
        }
        let (fetched, problems) = self.fetch_missing(pointers).await;
        if problems.is_empty() {
            Ok(Prepared {
                lease: Some(lease),
                fetched,
            })
        } else {
            Err(Error::Unavailable(problems))
        }
    }

    /// Each object once, a few at a time; what arrived and what did not.
    async fn fetch_missing(
        &self,
        pointers: BTreeMap<String, Pointer>,
    ) -> (Vec<Pointer>, Vec<Problem>) {
        let mut wanted = BTreeMap::new();
        for (path, pointer) in pointers {
            wanted
                .entry(pointer.sha256.clone())
                .or_insert((path, pointer));
        }
        let missing = wanted
            .into_values()
            .filter(|(_, p)| !self.cache.has(&p.sha256));
        let results: Vec<_> = futures_util::stream::iter(missing)
            .map(|(path, pointer)| async move {
                let outcome = self.fetch(&pointer).await;
                (path, pointer, outcome)
            })
            .buffer_unordered(PARALLEL)
            .collect()
            .await;
        let mut fetched = Vec::new();
        let mut problems = Vec::new();
        for (path, pointer, outcome) in results {
            match outcome {
                Ok(()) => fetched.push(pointer),
                Err(why) => problems.push(self.problem(path, &pointer, why)),
            }
        }
        (fetched, problems)
    }

    async fn fetch(&self, pointer: &Pointer) -> Result<(), Fetch> {
        let store = self.store().await.map_err(Fetch::Failed)?;
        let (mut sink, temp) =
            (self.cache.sink(pointer).await).map_err(|e| Fetch::Failed(format!("cache: {e}")))?;
        let outcome = match store.read(&pointer.sha256, &mut sink).await {
            Ok(()) => self.cache.finish(sink, &temp, pointer).await,
            Err(why) => Err(why),
        };
        if outcome.is_err() {
            let _ = tokio::fs::remove_file(&temp).await;
        }
        outcome
    }

    fn problem(&self, path: String, pointer: &Pointer, why: Fetch) -> Problem {
        let (kind, message) = match why {
            Fetch::Missing => (
                Kind::Missing,
                format!(
                    "{} ({} bytes) is not in the artifact store {}",
                    pointer.short(),
                    pointer.size,
                    self.settings.as_ref().map_or("", |s| s.location.as_str())
                ),
            ),
            Fetch::Mismatch(why) => (Kind::Mismatch, format!("{}: {why}", pointer.short())),
            Fetch::Failed(why) => (Kind::Failed, format!("{}: {why}", pointer.short())),
        };
        Problem {
            path,
            kind,
            message,
        }
    }

    fn remember<'a>(&self, pointers: impl Iterator<Item = &'a Pointer>) {
        let now = Instant::now();
        let mut recent = self
            .recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for pointer in pointers {
            recent.insert(pointer.sha256.clone(), now);
        }
    }

    /// Objects of drafts used within `keep_recent`; older ones are forgotten.
    pub fn recent(&self) -> BTreeSet<String> {
        let mut recent = self
            .recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        recent.retain(|_, used| used.elapsed() <= self.keep_recent);
        recent.keys().cloned().collect()
    }

    /// The cache locked for collection; `None` while anyone holds a lease
    /// or before anything was cached.
    pub fn exclusive(&self) -> std::io::Result<Option<Exclusive<'_>>> {
        self.cache.exclusive()
    }
}

impl std::fmt::Debug for Artifacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Artifacts")
            .field("store", &self.settings)
            .finish_non_exhaustive()
    }
}

impl Resolve for Artifacts {
    fn bytes(&self, pointer: &Pointer) -> Result<Vec<u8>, String> {
        self.cache.read(pointer)
    }

    fn max_inflated_bytes(&self) -> u64 {
        self.max_inflated
    }
}

/// Lower-case hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(64), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// A name part no other writer of this or another process uses.
pub(crate) fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{n}", std::process::id())
}
