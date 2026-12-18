//! Plugin delivery from the authoring system (its API "Plugins", v1.7):
//! the approved plugins are listed on the runtime port, each entry signed
//! with the release key. A server and the workbench keep their plugin
//! folder (`DECYRA_PLUGIN_DIR`) equal to that list: new versions verified
//! and installed atomically, versions no longer listed removed unless the
//! active revision uses them. The folder's fingerprint then rebuilds the
//! revision (`plugins.md` "Hot Reload").

mod entry;
mod folder;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::{info, warn};

use self::entry::Entry;
pub(crate) use self::folder::{contents, resolve};
use crate::pull::client::Client;

/// `DECYRA_PLUGIN_SYNC=1`: the runtime port, client and key ring of the
/// release pull (`DECYRA_PULL_*`), the plugin folder and the cadence.
#[derive(Clone)]
pub struct PluginSyncSettings {
    pub url: String,
    pub client_id: String,
    pub client_secret: String,
    /// Pinned Ed25519 public keys (hex) by key id, as for releases.
    pub keys: BTreeMap<String, String>,
    /// The plugin folder (`DECYRA_PLUGIN_DIR`).
    pub dir: PathBuf,
    /// Only these plugins (`DECYRA_PLUGIN_SYNC_NAMES`); empty: all.
    pub names: Vec<String>,
    /// How often the list is asked for (`DECYRA_PULL_SECONDS`).
    pub every: Duration,
    /// Largest download (`DECYRA_MAX_RELEASE_BYTES`).
    pub max_bytes: u64,
}

impl std::fmt::Debug for PluginSyncSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginSyncSettings").finish_non_exhaustive()
    }
}

/// A (name, version) of a plugin.
pub(crate) type Version = (String, String);

pub(crate) struct PluginSync {
    settings: PluginSyncSettings,
    client: Client,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The list's `ETag` once every entry of it is installed.
    etag: Option<String>,
    /// Every version of the last list (what the folder may hold).
    listed: Option<BTreeSet<Version>>,
    /// Entries of the last list that were not installed, for the report.
    problems: Vec<Value>,
    last: Option<Instant>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    schema_version: u32,
    plugins: Vec<Entry>,
}

impl PluginSync {
    pub fn new(settings: PluginSyncSettings) -> Result<Self> {
        let client = Client::new(
            &settings.url,
            &settings.client_id,
            &settings.client_secret,
            settings.max_bytes,
        )?;
        Ok(Self {
            settings,
            client,
            state: Mutex::new(State::default()),
        })
    }

    /// One sync when due (`now`: in any case): the list unless unchanged,
    /// new entries verified and installed, versions no longer listed
    /// removed unless in `in_use`. Answers whether the folder changed.
    pub async fn round(&self, in_use: &BTreeSet<Version>, now: bool) -> bool {
        let mut state = self.state.lock().await;
        let every = self.settings.every;
        if !now && state.last.is_some_and(|last| last.elapsed() < every) {
            return false;
        }
        state.last = Some(Instant::now());
        let mut changed = self.fetch(&mut state).await.unwrap_or_else(|error| {
            warn!(
                error = format!("{error:#}"),
                "plugins not synced; the folder stays"
            );
            false
        });
        if let Some(listed) = &state.listed {
            changed |= self.prune(listed, in_use);
        }
        changed
    }

    /// The problems of entries that were not installed.
    pub async fn problems(&self) -> Vec<Value> {
        self.state.lock().await.problems.clone()
    }

    /// The list, when it changed, and every entry of it installed.
    async fn fetch(&self, state: &mut State) -> Result<bool> {
        let found = self
            .client
            .json(&self.path(), state.etag.as_deref())
            .await?;
        let Some((list, etag)) = found else {
            return Ok(false);
        };
        let list: List = serde_json::from_value(list).context("plugin list")?;
        if list.schema_version != 1 {
            bail!("plugin list is not schema 1");
        }
        let (mut changed, mut problems) = (false, Vec::new());
        for entry in &list.plugins {
            match self.install(entry).await {
                Ok(installed) => changed |= installed,
                Err(error) => problems.push(entry.problem(&error)),
            }
        }
        for problem in problems.iter().filter(|p| !state.problems.contains(p)) {
            warn!(plugin = %problem["at"], error = %problem["message"], "plugin not installed");
        }
        let valid = list.plugins.iter().filter(|e| e.check_names().is_ok());
        state.listed = Some(valid.map(Entry::version).collect());
        // An entry that failed is asked for again next round.
        state.etag = etag.filter(|_| problems.is_empty());
        state.problems = problems;
        Ok(changed)
    }

    /// Installs `entry` unless it is there with the same content.
    async fn install(&self, entry: &Entry) -> Result<bool> {
        entry.check_names()?;
        let dir = self.settings.dir.clone();
        let (name, version) = entry.version();
        let want = (entry.sha256.clone(), entry.manifest_sha256.clone());
        let there = (dir.clone(), name.clone(), version.clone());
        let installed = tokio::task::spawn_blocking(move || {
            folder::installed(&there.0, &there.1, &there.2, &want)
        });
        if installed.await? {
            return Ok(false);
        }
        let verified = entry.fetch(&self.client, &self.settings.keys).await?;
        tokio::task::spawn_blocking(move || folder::install(&dir, &name, &version, &verified))
            .await??;
        info!(plugin = %entry.name, version = %entry.version, "plugin installed");
        Ok(true)
    }

    /// Removes what is no longer listed; with `names`, only among them.
    fn prune(&self, listed: &BTreeSet<Version>, in_use: &BTreeSet<Version>) -> bool {
        let names = &self.settings.names;
        let keep = |v: &Version| {
            listed.contains(v) || in_use.contains(v) || !(names.is_empty() || names.contains(&v.0))
        };
        let candidates: Vec<Version> = (folder::versions(&self.settings.dir).into_iter())
            .filter(|v| !keep(v))
            .collect();
        let mut removed = false;
        for (name, version) in &candidates {
            match folder::remove(&self.settings.dir, name, version) {
                Ok(()) => {
                    removed = true;
                    info!(plugin = %name, %version, "plugin removed (no longer approved)");
                }
                Err(error) => warn!(plugin = %name, %version, error = %error, "plugin not removed"),
            }
        }
        removed
    }

    fn path(&self) -> String {
        let path = "/api/decyra/runtime/v1/plugins".to_owned();
        if self.settings.names.is_empty() {
            return path;
        }
        format!("{path}?names={}", self.settings.names.join(","))
    }
}
