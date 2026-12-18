//! Settings of the release pull and the plugin sync (`DECYRA_PULL_*`,
//! `DECYRA_PLUGIN_SYNC*`, `DECYRA_MAX_RELEASE_BYTES`).

use std::time::Duration;

use anyhow::Result;

use super::{optional, required};

/// Releases are pulled with `DECYRA_PULL_URL`; with the plugin sync on
/// and no `DECYRA_SERVER` (the workbench) only plugins are.
pub(super) fn pull() -> Result<Option<crate::pull::PullSettings>> {
    let Ok(url) = std::env::var("DECYRA_PULL_URL") else {
        return Ok(None);
    };
    if plugin_sync_on() && std::env::var_os("DECYRA_SERVER").is_none() {
        return Ok(None);
    }
    let keys = pull_keys()?;
    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "processor".to_owned());
    Ok(Some(crate::pull::PullSettings {
        url,
        server: required("DECYRA_SERVER")?,
        instance: std::env::var("DECYRA_INSTANCE_ID").unwrap_or(host),
        client_id: required("DECYRA_PULL_CLIENT_ID")?,
        client_secret: required("DECYRA_PULL_CLIENT_SECRET")?,
        keys,
        every: Duration::from_secs(optional("DECYRA_PULL_SECONDS", "10")?),
        report_every: Duration::from_secs(optional("DECYRA_REPORT_SECONDS", "300")?),
        max_release_bytes: max_release_bytes()?,
    }))
}

/// `DECYRA_PULL_KEYS`: `<keyId>=<hex>,…`.
fn pull_keys() -> Result<std::collections::BTreeMap<String, String>> {
    Ok(required("DECYRA_PULL_KEYS")?
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(id, key)| (id.trim().to_owned(), key.trim().to_owned()))
        .collect())
}

fn plugin_sync_on() -> bool {
    std::env::var("DECYRA_PLUGIN_SYNC").is_ok_and(|v| matches!(v.trim(), "1" | "true"))
}

/// `DECYRA_PLUGIN_SYNC=1`: the release pull's port, client and keys, the
/// plugin folder and optionally `DECYRA_PLUGIN_SYNC_NAMES`.
pub(super) fn plugin_sync() -> Result<Option<crate::plugin_sync::PluginSyncSettings>> {
    if !plugin_sync_on() {
        return Ok(None);
    }
    let names: Vec<String> = std::env::var("DECYRA_PLUGIN_SYNC_NAMES")
        .unwrap_or_default()
        .split(',')
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect();
    let kebab =
        |n: &String| (n.bytes()).all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    anyhow::ensure!(
        names.iter().all(kebab),
        "DECYRA_PLUGIN_SYNC_NAMES: kebab-case names, comma-separated"
    );
    Ok(Some(crate::plugin_sync::PluginSyncSettings {
        url: required("DECYRA_PULL_URL")?,
        client_id: required("DECYRA_PULL_CLIENT_ID")?,
        client_secret: required("DECYRA_PULL_CLIENT_SECRET")?,
        keys: pull_keys()?,
        dir: required("DECYRA_PLUGIN_DIR")?.into(),
        names,
        every: Duration::from_secs(optional("DECYRA_PULL_SECONDS", "10")?),
        max_bytes: max_release_bytes()?,
    }))
}

/// `DECYRA_MAX_RELEASE_BYTES`: the largest release or plugin download.
fn max_release_bytes() -> Result<u64> {
    optional("DECYRA_MAX_RELEASE_BYTES", "1073741824")
}
