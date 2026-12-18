//! Datasource `lists`: list folders without an authoring system, from the
//! bundle (reloaded with it) or from an absolute path (polled). A new state
//! is used only when it checks out; otherwise the last good generation
//! stays, the failure is logged and counted (`decyra_source_failures`).

use std::any::Any;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use arc_swap::ArcSwap;
use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Generations, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use crate::folder::Folder;
use crate::index::{ListIndex, ListSource};
use crate::load::{Integrity, load};

/// The content name of its generations.
const CONTENT: &str = "lists";

pub(crate) struct ListsType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ListsConfig {
    /// The list folder: bundle-relative, or an absolute path outside the
    /// bundle (e.g. a mounted `ConfigMap`), which is polled.
    dir: String,
    /// Pinned Ed25519 public keys (hex) by key id; with any, the manifest
    /// must be signed (`manifest.sig`).
    #[serde(default)]
    signing_keys: BTreeMap<String, String>,
    /// The first line of the signed text; required with `signingKeys`.
    signature_domain: Option<String>,
    /// Every list file must be pinned by `sha256` in `manifest.json`.
    #[serde(default)]
    require_digests: bool,
    /// Absolute `dir`: how often to look for a new state.
    #[serde(default = "default_refresh")]
    refresh_seconds: u64,
    /// Key rules: formats by exact key type and the sensitive-key policy
    /// (on by default; a policy given here may only widen it).
    #[serde(default)]
    keys: crate::policy::KeyPolicy,
}

fn default_refresh() -> u64 {
    30
}

/// The served generation and how to get the next one.
pub struct FolderSource {
    current: ArcSwap<ListIndex>,
    integrity: Integrity,
    generations: Arc<Generations>,
    /// The digest of the folder last looked at, good or not.
    seen: Mutex<String>,
    name: String,
}

impl ListSource for FolderSource {
    fn current(&self) -> Result<Arc<ListIndex>, String> {
        Ok(self.current.load_full())
    }
}

impl FolderSource {
    /// The source with the first state of `folder`, which must check out.
    pub fn open(name: &str, folder: &Folder, integrity: Integrity) -> Result<Self, String> {
        let index = load(folder, &integrity)?.index()?;
        let generations = Arc::new(Generations::default());
        generations.verified(CONTENT, &index.generation);
        Ok(Self {
            seen: Mutex::new(index.generation.clone()),
            current: ArcSwap::from_pointee(index),
            integrity,
            generations,
            name: name.to_owned(),
        })
    }

    /// Takes `folder` as the next state when it checks out; otherwise keeps
    /// the current generation and answers why.
    pub fn offer(&self, folder: &Folder) -> Result<(), String> {
        let digest = folder.digest();
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if *seen == digest {
            if self.current.load().generation == digest {
                self.generations.confirmed(CONTENT);
            }
            return Ok(());
        }
        seen.clone_from(&digest);
        match load(folder, &self.integrity).and_then(crate::load::Loaded::index) {
            Ok(index) => {
                self.generations.verified(CONTENT, &index.generation);
                self.current.store(Arc::new(index));
                Ok(())
            }
            Err(error) => {
                self.generations.failed(CONTENT);
                warn!(datasource = %self.name, %error, "list folder refused, the last good generation stays");
                Err(error)
            }
        }
    }

    pub fn generations(&self) -> &Arc<Generations> {
        &self.generations
    }
}

/// Reads the folder again until the revision holding the source is gone.
async fn keep_current(source: Weak<FolderSource>, dir: PathBuf, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        let Some(source) = source.upgrade() else {
            return;
        };
        let path = dir.clone();
        match tokio::task::spawn_blocking(move || Folder::read(&path)).await {
            Ok(Ok(folder)) => {
                let _refused = source.offer(&folder);
            }
            Ok(Err(error)) => {
                source.generations.failed(CONTENT);
                warn!(datasource = %source.name, %error, "list folder not read, the last good generation stays");
            }
            Err(error) => warn!(%error, "list folder reader stopped"),
        }
    }
}

#[async_trait]
impl DatasourceType for ListsType {
    fn kind(&self) -> &'static str {
        "lists"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ListsConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: ListsConfig = parse_config(config)?;
        if !config.signing_keys.is_empty() && config.signature_domain.is_none() {
            return Err("signingKeys need signatureDomain".into());
        }
        let integrity = Integrity {
            signing_keys: config.signing_keys,
            signature_domain: config.signature_domain,
            require_digests: config.require_digests,
            assigned: cx.assigned_lists().map(<[String]>::to_vec),
            keys: config.keys.checked().map_err(|e| format!("keys: {e}"))?,
        };
        let absolute = PathBuf::from(&config.dir);
        let folder = if absolute.is_absolute() {
            Folder::read(&absolute)?
        } else {
            let paths = cx.paths_under(&config.dir);
            if paths.is_empty() {
                return Err(format!("dir '{}': no files in the bundle", config.dir));
            }
            Folder::from_bundle(&config.dir, &paths, |p| {
                cx.file_bytes(p).ok().map(<[u8]>::to_vec)
            })
        };
        let name = cx.datasource();
        let source = FolderSource::open(name, &folder, integrity)
            .map(Arc::new)
            .map_err(|e| format!("{}: {e}", folder.origin))?;
        if absolute.is_absolute() {
            let every = Duration::from_secs(config.refresh_seconds.max(1));
            tokio::spawn(keep_current(Arc::downgrade(&source), absolute, every));
        }
        let native: Arc<dyn Any + Send + Sync> =
            Arc::new(Arc::clone(&source) as Arc<dyn ListSource>);
        Ok(Connection {
            native: vec![native],
            generations: Some(Arc::clone(&source.generations)),
            ..Connection::default()
        })
    }
}
