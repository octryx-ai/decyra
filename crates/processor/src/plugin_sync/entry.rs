//! One entry of the plugin list: its signature over name, version and both
//! SHA-256, then manifest and component fetched and checked against them.
//! Nothing that fails a check leaves this module.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Version;
use crate::pull::client::Client;
use crate::pull::signature::Signature;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    pub name: String,
    pub version: String,
    /// SHA-256 of the component.
    pub sha256: String,
    pub manifest_sha256: String,
    pub signature: Signature,
}

/// What a plugin's `plugin.yaml` says about itself (the rest is checked
/// when the plugin loads).
#[derive(Deserialize)]
pub(super) struct Manifest {
    pub name: String,
    pub version: String,
    pub component: String,
    pub sha256: String,
}

/// Manifest and component bytes that match the signed entry.
pub(super) struct Verified {
    pub manifest: Vec<u8>,
    pub component: Vec<u8>,
    /// The component's file name next to `plugin.yaml`.
    pub file: String,
}

impl Entry {
    pub fn version(&self) -> Version {
        (self.name.clone(), self.version.clone())
    }

    /// A kebab-case name and a `major.minor.patch` version: safe as folder
    /// names and in paths.
    pub fn check_names(&self) -> Result<()> {
        let kebab = !self.name.is_empty()
            && self.name.split('-').all(|part| {
                !part.is_empty()
                    && (part.bytes()).all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            });
        ensure!(kebab, "name '{}' is not kebab-case", self.name);
        ensure!(
            semver(&self.version),
            "version '{}' is not major.minor.patch",
            self.version
        );
        Ok(())
    }

    /// `{at, message}` for the report.
    pub fn problem(&self, error: &anyhow::Error) -> Value {
        json!({
            "at": format!("plugins/{}/{}", self.name, self.version),
            "message": format!("plugin not installed: {error:#}"),
        })
    }

    /// The signature first, then manifest and component, each against its
    /// signed SHA-256; the manifest must name this entry and component.
    pub async fn fetch(
        &self,
        client: &Client,
        keys: &BTreeMap<String, String>,
    ) -> Result<Verified> {
        let message = format!(
            "DECYRA-PLUGIN-V1\n{}\n{}\n{}\n{}\n{}",
            self.signature.key_id, self.name, self.version, self.sha256, self.manifest_sha256
        );
        self.signature.verify(keys, &message)?;
        let at = format!(
            "/api/decyra/runtime/v1/plugins/{}/{}",
            self.name, self.version
        );
        let manifest = client.bytes(&format!("{at}/plugin.yaml")).await?;
        same_sha256("plugin.yaml", &manifest, &self.manifest_sha256)?;
        let file = self.check_manifest(&manifest)?;
        let component = client.bytes(&format!("{at}/component")).await?;
        same_sha256("component", &component, &self.sha256)?;
        Ok(Verified {
            manifest,
            component,
            file,
        })
    }

    /// The component's file name, when the manifest is this entry's.
    fn check_manifest(&self, bytes: &[u8]) -> Result<String> {
        let text = std::str::from_utf8(bytes).context("plugin.yaml is not UTF-8")?;
        let manifest: Manifest = serde_saphyr::from_str(text).context("plugin.yaml")?;
        if manifest.name != self.name || manifest.version != self.version {
            bail!("plugin.yaml names {}@{}", manifest.name, manifest.version);
        }
        ensure!(
            manifest.sha256.eq_ignore_ascii_case(&self.sha256),
            "plugin.yaml pins sha256 {}, the entry {}",
            manifest.sha256,
            self.sha256
        );
        ensure!(
            plain_file(&manifest.component),
            "plugin.yaml: component '{}' is not a plain file name",
            manifest.component
        );
        Ok(manifest.component)
    }
}

fn same_sha256(what: &str, bytes: &[u8], signed: &str) -> Result<()> {
    let actual = decyra_sdk::sha256_hex(bytes);
    ensure!(
        actual.eq_ignore_ascii_case(signed),
        "{what} has sha256 {actual}, not the signed {signed}"
    );
    Ok(())
}

/// `major.minor.patch`, digits only.
pub(super) fn semver(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3
        && (parts.iter()).all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A file name next to `plugin.yaml`: no separators, not hidden, not `..`.
pub(super) fn plain_file(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && name != "plugin.yaml"
}
