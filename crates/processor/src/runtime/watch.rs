//! What keeps the bundle current: the release pull, otherwise the watcher
//! of the bundle directory (with the plugin sync when it is on).

use std::sync::Arc;

use tracing::warn;

use super::Runtime;

impl Runtime {
    /// Starts what keeps the bundle current: pulling releases from the
    /// authoring system, otherwise the directory watcher.
    pub fn start_bundle_source(self: Arc<Self>) {
        match self.settings.pull.clone() {
            Some(pull) => {
                tokio::spawn(crate::pull::run(self, pull));
            }
            None => {
                tokio::spawn(self.watch());
            }
        }
    }

    /// Polls for bundle and plugin changes until shutdown. Each round compares
    /// file metadata only; the bundle is read and hashed when that changed.
    /// The plugin sync runs when due; what it changes in the folder
    /// changes the providers' fingerprint, so the revision is rebuilt.
    pub async fn watch(self: Arc<Self>) {
        let mut seen = None;
        loop {
            self.sync_plugins(false).await;
            let stamp = self.stamp().await;
            if stamp.is_none() || stamp != seen {
                seen = stamp;
                if let Err(error) = self.reload().await {
                    warn!(
                        error = format!("{error:#}"),
                        "bundle rejected; keeping the current revision"
                    );
                    // Objects that could not be fetched are asked for again.
                    if error.is::<decyra_artifacts::Error>() {
                        seen = None;
                    }
                }
                self.collect_artifacts(Some(&self.settings.bundle)).await;
            }
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                () = tokio::time::sleep(self.settings.reload_every) => {}
            }
        }
    }
}
