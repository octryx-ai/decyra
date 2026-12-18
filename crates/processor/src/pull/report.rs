//! The instance report to the authoring system: what runs (or why not),
//! the variable catalogs, the fields outside the input contracts and the
//! invalid values of named ones, the lists served and their hits, the
//! per-step figures since the last delivered report, and the plugins in
//! the plugin folder.

use std::time::Instant;

use anyhow::Result;
use serde_json::{Value, json};
use tracing::warn;

use super::client::Client;
use super::{Manifest, PullSettings, Seen};
use crate::runtime::Runtime;

/// Sends the last report again once `report_every` has passed, with the
/// field counts, figures and plugins as they are now; a failure is retried
/// next round.
pub(super) async fn repeat(
    client: &Client,
    settings: &PullSettings,
    rt: &Runtime,
    seen: &mut Seen,
) {
    let Some((sent, body)) = seen.report.as_mut() else {
        return;
    };
    if settings.report_every.is_zero() || sent.elapsed() < settings.report_every {
        return;
    }
    body["unknownFields"] = rt.metrics.fields.unknown.report();
    body["invalidFields"] = rt.metrics.fields.invalid.report();
    body["lists"] = rt.metrics.sources.lists_report();
    match post(client, settings, rt, body, &mut seen.figures).await {
        Ok(()) => *sent = Instant::now(),
        Err(error) => warn!(error = format!("{error:#}"), "report not repeated"),
    }
}

/// Tells the authoring system what runs: active or why not, the variable
/// catalogs and the fields outside the input contracts. Answers what it
/// sent, without the plugin parts (added anew on every send).
pub(super) async fn report(
    client: &Client,
    settings: &PullSettings,
    manifest: &Manifest,
    rt: &Runtime,
    error: Option<&anyhow::Error>,
    figures: &mut crate::figures::Snapshot,
) -> Result<Value> {
    let revision = rt.current();
    let body = json!({
        "schemaVersion": 1,
        "instance": settings.instance,
        "release": manifest.release,
        "digest": manifest.digest,
        "status": if error.is_some() { "rejected" } else { "active" },
        "activeDigest": revision.as_ref().map(|r| r.digest.clone()),
        "problems": error.map_or_else(Vec::new, crate::workbench::problems),
        "catalogs": revision.as_ref().map_or(Value::Null, |r| json!(r.catalogs())),
        "unknownFields": rt.metrics.fields.unknown.report(),
        "invalidFields": rt.metrics.fields.invalid.report(),
        "lists": rt.metrics.sources.lists_report(),
    });
    post(client, settings, rt, &body, figures).await?;
    Ok(body)
}

/// Posts `body` with `plugins` (what the plugin folder holds), the
/// problems of plugins that were not installed and the `figures` since
/// `last`, which moves on once they were delivered.
async fn post(
    client: &Client,
    settings: &PullSettings,
    rt: &Runtime,
    body: &Value,
    last: &mut crate::figures::Snapshot,
) -> Result<()> {
    let mut sent = body.clone();
    rt.plugins_report(&mut sent).await;
    let (figures, snapshot) = rt.metrics.figures(last);
    sent["figures"] = figures;
    let path = format!("/api/decyra/runtime/v1/servers/{}/reports", settings.server);
    client.post(&path, &sent).await?;
    *last = snapshot;
    Ok(())
}
