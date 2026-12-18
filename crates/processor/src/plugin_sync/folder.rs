//! The plugin folder on disk, `<dir>/<name>/<version>/{plugin.yaml,
//! <component>}` (the loader's layout, `modules/wasm/src/plugin/folder.rs`):
//! what is installed, atomic installs, removal, and the versions a bundle
//! resolves to.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::Version;
use super::entry::{Manifest, Verified, plain_file, semver};

/// `name@version` is there with the component `sha256` and the manifest
/// `manifest_sha256` (`want`): nothing to fetch.
pub(super) fn installed(dir: &Path, name: &str, version: &str, want: &(String, String)) -> bool {
    let at = dir.join(name).join(version);
    let Ok(text) = std::fs::read(at.join("plugin.yaml")) else {
        return false;
    };
    if !decyra_sdk::sha256_hex(&text).eq_ignore_ascii_case(&want.1) {
        return false;
    }
    let Some(manifest) = manifest(&text) else {
        return false;
    };
    std::fs::read(at.join(&manifest.component))
        .is_ok_and(|bytes| decyra_sdk::sha256_hex(&bytes).eq_ignore_ascii_case(&want.0))
}

/// Writes `verified` into a temporary sibling folder and renames it into
/// place, so the loader sees the old version or the whole new one.
pub(super) fn install(dir: &Path, name: &str, version: &str, verified: &Verified) -> Result<()> {
    let parent = dir.join(name);
    std::fs::create_dir_all(&parent).with_context(|| format!("create {}", parent.display()))?;
    let unique = format!("{version}-{}-{}", std::process::id(), nanos());
    let temp = parent.join(format!(".sync-{unique}"));
    let written = write(&temp, verified);
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&temp);
        return written;
    }
    let target = parent.join(version);
    let old = parent.join(format!(".old-{unique}"));
    let replaced = target.exists();
    if replaced {
        std::fs::rename(&target, &old).context("move the old version aside")?;
    }
    if let Err(error) = std::fs::rename(&temp, &target) {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(error).context("rename into place");
    }
    if replaced {
        let _ = std::fs::remove_dir_all(&old);
    }
    Ok(())
}

fn write(temp: &Path, verified: &Verified) -> Result<()> {
    std::fs::create_dir(temp).with_context(|| format!("create {}", temp.display()))?;
    std::fs::write(temp.join("plugin.yaml"), &verified.manifest).context("write plugin.yaml")?;
    std::fs::write(temp.join(&verified.file), &verified.component).context("write component")?;
    Ok(())
}

/// Removes `name@version`, and the plugin's folder once it is empty.
pub(super) fn remove(dir: &Path, name: &str, version: &str) -> std::io::Result<()> {
    std::fs::remove_dir_all(dir.join(name).join(version))?;
    let _ = std::fs::remove_dir(dir.join(name));
    Ok(())
}

/// Every `<name>/<major.minor.patch>` folder (hidden ones skipped).
pub(super) fn versions(dir: &Path) -> BTreeSet<Version> {
    let mut all = BTreeSet::new();
    for name in folders(dir) {
        for version in folders(&dir.join(&name)).into_iter().filter(|v| semver(v)) {
            all.insert((name.clone(), version));
        }
    }
    all
}

/// `[{name, version, sha256}]` of what the folder holds (`sha256` as the
/// manifest pins it), for the instance report.
pub(crate) fn contents(dir: &Path) -> Vec<Value> {
    let read = |(name, version): Version| {
        let text = std::fs::read(dir.join(&name).join(&version).join("plugin.yaml")).ok()?;
        let manifest = manifest(&text)?;
        Some(json!({"name": name, "version": version, "sha256": manifest.sha256}))
    };
    versions(dir).into_iter().filter_map(read).collect()
}

/// The versions the loader picks for `wants` (name, exact version or
/// range): the highest that fits, as `folder.rs` of the plugin host does.
pub(crate) fn resolve(dir: &Path, wants: &[Version]) -> BTreeSet<Version> {
    let all = versions(dir);
    let number = |v: &str| -> Vec<u64> { v.split('.').filter_map(|p| p.parse().ok()).collect() };
    let pick = |(name, want): &Version| {
        (all.iter())
            .filter(|(n, v)| n == name && decyra_model::steps::version_fits(want, v))
            .max_by_key(|(_, v)| number(v))
            .cloned()
    };
    wants.iter().filter_map(pick).collect()
}

fn manifest(bytes: &[u8]) -> Option<Manifest> {
    let manifest: Manifest = serde_saphyr::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
    plain_file(&manifest.component).then_some(manifest)
}

fn folders(dir: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect()
}

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}
