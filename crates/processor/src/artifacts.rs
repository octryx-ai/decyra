//! Large bundle files behind pointers, in the processor: fetched before a
//! bundle loads and counted; after every load the cache is collected down
//! to what the active revision, the last good release, the bundle just
//! tried and recent drafts need, and old release folders go with it
//!.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use decyra_artifacts::{Artifacts, Collected, Error, Kind, Prepared};
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;
use tracing::{debug, info, warn};

use crate::runtime::Runtime;

#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
struct Fetch {
    result: &'static str,
}

/// `decyra_artifact_*`.
#[derive(Default)]
pub struct ArtifactMetrics {
    fetches: Family<Fetch, Counter>,
    fetched_bytes: Counter,
    cache_bytes: Gauge,
    cache_files: Gauge,
    removed: Counter,
}

impl ArtifactMetrics {
    pub fn register(&self, registry: &mut Registry) {
        registry.register(
            "artifact_fetches",
            "Objects fetched from the artifact store by result (ok, missing, mismatch, failed)",
            self.fetches.clone(),
        );
        registry.register(
            "artifact_fetched_bytes",
            "Bytes fetched from the artifact store",
            self.fetched_bytes.clone(),
        );
        registry.register(
            "artifact_cache_bytes",
            "Bytes in the local artifact cache after the last collection",
            self.cache_bytes.clone(),
        );
        registry.register(
            "artifact_cache_files",
            "Objects in the local artifact cache after the last collection",
            self.cache_files.clone(),
        );
        registry.register(
            "artifact_removed",
            "Objects removed from the local artifact cache",
            self.removed.clone(),
        );
    }

    fn fetched(&self, outcome: &Result<Prepared, Error>) {
        let count = |result| {
            self.fetches.get_or_create(&Fetch { result }).inc();
        };
        match outcome {
            Ok(prepared) => prepared.fetched.iter().for_each(|pointer| {
                count("ok");
                self.fetched_bytes.inc_by(pointer.size);
            }),
            Err(Error::Unavailable(problems)) => problems.iter().for_each(|p| {
                count(match p.kind {
                    Kind::Missing => "missing",
                    Kind::Mismatch => "mismatch",
                    Kind::Failed => "failed",
                });
            }),
            Err(Error::Cache(_)) => count("failed"),
        }
    }

    fn collected(&self, collected: &Collected) {
        self.cache_bytes
            .set(i64::try_from(collected.bytes).unwrap_or(i64::MAX));
        self.cache_files
            .set(i64::try_from(collected.files).unwrap_or(i64::MAX));
        self.removed.inc_by(collected.removed as u64);
    }
}

/// What stays: objects by SHA-256, folders whose pointers count too, and
/// release folders by digest (pull mode).
struct Keep {
    objects: BTreeSet<String>,
    dirs: Vec<PathBuf>,
    releases: Option<(PathBuf, BTreeSet<String>)>,
}

impl Runtime {
    /// Fetches what `dir` points to; `remember` keeps a draft's objects.
    pub async fn prepare(&self, dir: &Path, remember: bool) -> Result<Prepared, Error> {
        let outcome = self.artifacts.prepare(dir, remember).await;
        self.metrics.artifacts.fetched(&outcome);
        if let Err(error) = &outcome {
            warn!(error = %error, "bundle artifacts not available");
        }
        outcome
    }

    /// Collects the cache after a load (`tried`: the bundle folder just
    /// loaded, if any). Skipped while anyone holds a lease; the next load
    /// collects then.
    pub async fn collect_artifacts(&self, tried: Option<&Path>) {
        let keep = self.keep(tried);
        let artifacts = Arc::clone(&self.artifacts);
        let done = tokio::task::spawn_blocking(move || collect(&artifacts, keep)).await;
        match done {
            Ok(Ok(Some(collected))) => {
                self.metrics.artifacts.collected(&collected);
                if collected.removed > 0 {
                    info!(
                        removed = collected.removed,
                        bytes = collected.removed_bytes,
                        kept = collected.files,
                        "artifact cache collected"
                    );
                }
            }
            Ok(Ok(None)) => debug!("artifact cache in use; collected after the next load"),
            Ok(Err(error)) => warn!(error = %error, "artifact cache not collected"),
            Err(error) => warn!(error = %error, "artifact cache not collected"),
        }
    }

    fn keep(&self, tried: Option<&Path>) -> Keep {
        let active = self.current();
        let mut objects = active
            .as_ref()
            .map_or_else(BTreeSet::new, |r| r.artifacts.clone());
        objects.extend(self.artifacts.recent());
        let mut dirs: Vec<PathBuf> = tried.map(Path::to_path_buf).into_iter().collect();
        let releases = self.release_cache().map(|cache| {
            let mut digests: BTreeSet<String> = active.iter().map(|r| r.digest.clone()).collect();
            if let Some(good) = last_good(&cache) {
                dirs.push(cache.join(&good));
                digests.insert(good);
            }
            let name = tried.and_then(Path::file_name);
            digests.extend(name.map(|n| n.to_string_lossy().into_owned()));
            (cache, digests)
        });
        Keep {
            objects,
            dirs,
            releases,
        }
    }

    /// The folder of pulled releases (pull mode).
    fn release_cache(&self) -> Option<PathBuf> {
        self.settings
            .pull
            .is_some()
            .then(|| self.settings.bundle.clone())
    }
}

/// The digest in `<cache>/active`: the last good release.
pub(crate) fn last_good(cache: &Path) -> Option<String> {
    let digest = std::fs::read_to_string(cache.join("active")).ok()?;
    Some(digest.trim().to_owned()).filter(|d| !d.is_empty())
}

fn collect(artifacts: &Artifacts, mut keep: Keep) -> std::io::Result<Option<Collected>> {
    for dir in &keep.dirs {
        if let Ok(pointers) = decyra_model::pointers_dir(dir) {
            keep.objects
                .extend(pointers.into_values().map(|p| p.sha256));
        }
    }
    let Some(exclusive) = artifacts.exclusive()? else {
        return Ok(None);
    };
    let collected = exclusive.collect(&keep.objects)?;
    if let Some((cache, digests)) = &keep.releases {
        prune_releases(cache, digests)?;
    }
    Ok(Some(collected))
}

/// Removes release folders (`<digest>`, `<digest>.partial`) not in `keep`.
fn prune_releases(cache: &Path, keep: &BTreeSet<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(cache)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let digest = name.strip_suffix(".partial").unwrap_or(&name);
        let release = digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit());
        if release && (name.ends_with(".partial") || !keep.contains(digest)) {
            std::fs::remove_dir_all(cache.join(&name))?;
        }
    }
    Ok(())
}
