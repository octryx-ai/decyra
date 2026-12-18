//! What a reload compares: the bundle and what the plugin providers would
//! load (a new approved plugin version changes that, not the bundle).

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;

use super::Runtime;

impl Runtime {
    /// The bundle digest of `dir` and the providers' fingerprint. Reading
    /// and hashing a large bundle takes a while: off the async workers.
    pub(super) async fn digests(self: &Arc<Self>, dir: &Path) -> Result<(String, String)> {
        let (path, runtime) = (dir.to_path_buf(), Arc::clone(self));
        let digest = tokio::task::spawn_blocking(move || {
            Ok::<_, std::io::Error>((
                decyra_model::digest_dir(&path)?,
                runtime.registry.fingerprint(),
            ))
        });
        Ok(digest.await??)
    }

    /// The cheap stamp of the bundle's file metadata with the providers'
    /// fingerprint; `None` when the bundle cannot be read.
    pub(super) async fn stamp(self: &Arc<Self>) -> Option<(decyra_model::Stamp, String)> {
        let (dir, runtime) = (self.settings.bundle.clone(), Arc::clone(self));
        let stamp = tokio::task::spawn_blocking(move || {
            Some((
                decyra_model::stamp_dir(&dir).ok()?,
                runtime.registry.fingerprint(),
            ))
        });
        stamp.await.ok().flatten()
    }

    /// The folder of the bundle requests run on: standalone the bundle
    /// folder, pull mode the active release in the cache (`None` before one).
    pub fn bundle_dir(&self) -> Option<std::path::PathBuf> {
        if self.settings.pull.is_none() {
            return Some(self.settings.bundle.clone());
        }
        let active = self.current()?;
        Some(self.settings.bundle.join(&active.digest))
    }
}
