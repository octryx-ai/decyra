//! Delivery from the authoring system (`docs/delivery-contract.md`): the
//! server pulls its released bundle — a signed manifest and a ZIP — checks
//! the Ed25519 signature against pinned keys and the content against the
//! digest, activates it like any revision and reports the outcome; the
//! report is repeated every `report_every` while the server runs, so the
//! authoring system sees which instances are alive. Without the authoring
//! system it starts with the last good bundle.

pub(crate) mod client;
pub use client::check_url;
mod report;
pub(crate) mod signature;
mod unpack;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use tracing::{info, warn};

use self::client::Client;
use self::report::{repeat, report};
use self::signature::Signature;
use crate::runtime::Runtime;

/// `DECYRA_PULL_*`: where the server's releases come from.
#[derive(Clone)]
pub struct PullSettings {
    pub url: String,
    pub server: String,
    pub instance: String,
    pub client_id: String,
    pub client_secret: String,
    /// Pinned Ed25519 public keys (hex) by key id.
    pub keys: BTreeMap<String, String>,
    pub every: Duration,
    /// Repeat the last report this often (`DECYRA_REPORT_SECONDS`); zero:
    /// only after each release, as before.
    pub report_every: Duration,
    /// Largest release ZIP (`DECYRA_MAX_RELEASE_BYTES`).
    pub max_release_bytes: u64,
}

impl std::fmt::Debug for PullSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PullSettings").finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    server: String,
    release: String,
    digest: String,
    bundle: String,
    signature: Signature,
}

pub async fn run(rt: Arc<Runtime>, settings: PullSettings) {
    let client = Client::new(
        &settings.url,
        &settings.client_id,
        &settings.client_secret,
        settings.max_release_bytes,
    );
    let client = match client {
        Ok(client) => client,
        Err(error) => return warn!(error = format!("{error:#}"), "pull cannot start"),
    };
    if let Some(dir) = last_good(&rt.settings.bundle) {
        if let Err(error) = rt.load(&dir).await {
            warn!(error = format!("{error:#}"), "last good release not loaded");
        }
        rt.collect_artifacts(Some(&dir)).await;
    }
    let mut seen = Seen::default();
    while !rt.shutdown.is_cancelled() {
        if let Err(error) = round(&rt, &client, &settings, &mut seen).await {
            warn!(
                error = format!("{error:#}"),
                "release not pulled; the active one stays"
            );
        }
        tokio::select! {
            () = rt.shutdown.cancelled() => return,
            () = tokio::time::sleep(settings.every) => {}
        }
    }
}

/// The manifest's `ETag` once it is done with, and the last failure
/// reported (a release whose objects cannot be fetched yet is asked for
/// again every round, but reported once per problem).
#[derive(Default)]
struct Seen {
    etag: Option<String>,
    failure: Option<String>,
    /// The last report and when it was sent, to repeat it.
    report: Option<(Instant, Value)>,
    /// What the figures of the last delivered report covered.
    figures: crate::figures::Snapshot,
}

/// One poll: a new release is verified, activated and reported.
async fn round(
    rt: &Arc<Runtime>,
    client: &Client,
    settings: &PullSettings,
    seen: &mut Seen,
) -> Result<()> {
    // Before any activation and on every poll; a changed folder asks for
    // the release again, so it is rebuilt (or retried) with the plugins.
    if rt.sync_plugins(true).await {
        seen.etag = None;
    }
    let path = format!("/api/decyra/runtime/v1/servers/{}/release", settings.server);
    let Some((manifest, next)) = client.json(&path, seen.etag.as_deref()).await? else {
        repeat(client, settings, rt, seen).await;
        return Ok(());
    };
    let manifest: Manifest = serde_json::from_value(manifest).context("release manifest")?;
    let outcome = activate(rt, client, settings, &manifest).await;
    let failure = (outcome.as_ref().err()).map(|e| format!("{}: {e:#}", manifest.digest));
    if failure.is_none() || failure != seen.failure {
        let error = outcome.as_ref().err();
        let body = report(client, settings, &manifest, rt, error, &mut seen.figures).await?;
        seen.report = Some((Instant::now(), body));
    } else {
        repeat(client, settings, rt, seen).await;
    }
    // Objects not fetched or datasources not connected yet: asked again.
    let unresolved = (outcome.as_ref().err()).is_some_and(|e| {
        e.is::<decyra_artifacts::Error>() || e.is::<crate::connect::Unconnected>()
    });
    if !unresolved {
        seen.etag = next;
    }
    seen.failure = failure;
    outcome
}

/// Under a lease on the artifact cache from unpacking to remembering, so
/// a collection (also of another replica on a shared volume) cannot remove
/// the release meanwhile; collected afterwards.
async fn activate(
    rt: &Arc<Runtime>,
    client: &Client,
    settings: &PullSettings,
    manifest: &Manifest,
) -> Result<()> {
    verify(manifest, settings)?;
    let lease = rt.artifacts.lease().await;
    let (cache, digest) = (rt.settings.bundle.clone(), manifest.digest.clone());
    let unpacked = tokio::task::spawn_blocking(move || unpack::cached(&cache, &digest)).await?;
    let dir = if let Some(dir) = unpacked {
        dir
    } else {
        let zip = client.bytes(&manifest.bundle).await?;
        let (cache, digest) = (rt.settings.bundle.clone(), manifest.digest.clone());
        let max = rt.settings.artifacts.max_inflated;
        tokio::task::spawn_blocking(move || unpack::unpack(&cache, &zip, &digest, max)).await??
    };
    let loaded = load(rt, &dir, manifest).await;
    drop(lease);
    rt.collect_artifacts(Some(&dir)).await;
    loaded
}

async fn load(rt: &Arc<Runtime>, dir: &Path, manifest: &Manifest) -> Result<()> {
    // A server runs what the workbench checked, never its own compilation.
    if decyra_authoring::is_authoring(dir) {
        bail!(
            "release {} is in the project form ({}): the authoring system must deliver \
             the bundle its workbench compiled (POST /compile)",
            manifest.release,
            decyra_authoring::SERVER_FILE
        );
    }
    (rt.metrics.sources).name_release(&manifest.digest, &manifest.release);
    rt.load(dir).await?;
    if rt.current().is_none_or(|r| r.digest != manifest.digest) {
        let why = rt.rejection().unwrap_or_default();
        bail!("release {} was rejected before: {why}", manifest.release);
    }
    std::fs::write(rt.settings.bundle.join("active"), &manifest.digest).context("remember")?;
    info!(release = %manifest.release, "release active");
    Ok(())
}

/// The manifest is for this server and signed by a pinned key over
/// `DECYRA-RELEASE-V1\n<keyId>\n<server>\n<release>\n<digest>` (the
/// authoring system's signed-pull layout: domain, key id, lines).
fn verify(manifest: &Manifest, settings: &PullSettings) -> Result<()> {
    if manifest.schema_version != 1 || manifest.server != settings.server {
        bail!("manifest is not schema 1 for server '{}'", settings.server);
    }
    let signature = &manifest.signature;
    let message = format!(
        "DECYRA-RELEASE-V1\n{}\n{}\n{}\n{}",
        signature.key_id, manifest.server, manifest.release, manifest.digest
    );
    signature.verify(&settings.keys, &message)
}

fn last_good(cache: &Path) -> Option<PathBuf> {
    let dir = cache.join(crate::artifacts::last_good(cache)?);
    dir.is_dir().then_some(dir)
}
