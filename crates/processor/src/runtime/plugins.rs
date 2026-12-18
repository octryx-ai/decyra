//! The plugin folder from the runtime's side: the registry loads plugins
//! from `DECYRA_PLUGIN_DIR`, the sync keeps that folder equal to the
//! approved plugins, and the versions the active revision uses stay.

use std::collections::BTreeSet;

use decyra_sdk::Registry;
use serde_json::Value;
use tracing::warn;

use super::{Runtime, lock};
use crate::plugin_sync::{PluginSync, Version};
use crate::revision::Revision;
use crate::settings::Settings;

/// What the active revision was built with.
#[derive(Default)]
pub(super) struct Loaded {
    /// The providers' fingerprint then.
    pub fingerprint: String,
    /// The folder versions it uses.
    pub in_use: BTreeSet<Version>,
}

/// Every linked module; plugins from the configured plugin folder.
pub(super) fn registry(settings: &Settings) -> Registry {
    #[allow(unused_mut)]
    let mut registry = Registry::linked();
    #[cfg(feature = "wasm")]
    if let Some(dir) = &settings.plugin_dir {
        registry.block_provider(decyra_module_wasm::plugin_provider(Some(dir.clone())));
    }
    #[cfg(not(feature = "wasm"))]
    let _ = settings;
    registry
}

/// The sync when `DECYRA_PLUGIN_SYNC` is on.
pub(super) fn sync(settings: &Settings) -> Option<PluginSync> {
    let sync = PluginSync::new(settings.plugin_sync.clone()?);
    sync.inspect_err(|error| warn!(error = format!("{error:#}"), "plugin sync cannot start"))
        .ok()
}

impl Runtime {
    /// Syncs the plugin folder when due (`now`: in any case), keeping what
    /// the active revision uses. Answers whether the folder changed; false
    /// without the sync.
    pub(crate) async fn sync_plugins(&self, now: bool) -> bool {
        let Some(sync) = &self.plugin_sync else {
            return false;
        };
        let in_use = lock(&self.plugins).in_use.clone();
        sync.round(&in_use, now).await
    }

    /// Adds `plugins` (`[{name, version, sha256}]`, what the folder holds)
    /// to a report, and the problems of plugins the sync did not install.
    pub(crate) async fn plugins_report(&self, report: &mut Value) {
        let Some(dir) = &self.settings.plugin_dir else {
            return;
        };
        let held = tokio::task::spawn_blocking({
            let dir = dir.clone();
            move || crate::plugin_sync::contents(&dir)
        });
        report["plugins"] = Value::Array(held.await.unwrap_or_default());
        let Some(sync) = &self.plugin_sync else {
            return;
        };
        let problems = sync.problems().await;
        if let Some(all) = report["problems"].as_array_mut() {
            all.extend(problems);
        } else if !problems.is_empty() {
            report["problems"] = Value::Array(problems);
        }
    }

    /// Remembers the fingerprint `revision` was built with and the folder
    /// versions it resolved to.
    pub(super) fn remember_plugins(&self, fingerprint: String, revision: &Revision) {
        let in_use = (self.settings.plugin_dir.as_deref()).map_or_else(BTreeSet::new, |dir| {
            crate::plugin_sync::resolve(dir, &revision.plugins)
        });
        *lock(&self.plugins) = Loaded {
            fingerprint,
            in_use,
        };
    }
}
