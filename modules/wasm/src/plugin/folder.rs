//! The server's plugin folder (`DECYRA_PLUGIN_DIR`): approved plugins as
//! `<name>/<version>/plugin.yaml` next to their component. Several versions
//! may lie side by side; a bundle picks one by version or range.

use std::path::{Path, PathBuf};

use super::manifest::Manifest;

pub(crate) struct Folder(PathBuf);

impl Folder {
    pub fn new(dir: PathBuf) -> Self {
        Self(dir)
    }

    /// The manifest and component of `name` at the highest version that
    /// fits `want` (`1.2.0` exactly, `1.2` or `1` as a range).
    pub fn find(&self, name: &str, want: &str) -> Result<(Manifest, Vec<u8>), String> {
        let dir = self.0.join(name);
        let version = versions(&dir)
            .into_iter()
            .filter(|(text, _)| decyra_model::steps::version_fits(want, text))
            .max_by_key(|(_, parts)| *parts)
            .map(|(text, _)| text)
            .ok_or_else(|| {
                format!(
                    "no version {want} of plugin '{name}' in {}",
                    self.0.display()
                )
            })?;
        let dir = dir.join(&version);
        let text = std::fs::read_to_string(dir.join("plugin.yaml"))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let manifest: Manifest = serde_saphyr::from_str(&text)
            .map_err(|e| format!("{}/plugin.yaml: {e}", dir.display()))?;
        if manifest.name != name || manifest.version != version {
            return Err(format!(
                "{}/plugin.yaml names {}@{}",
                dir.display(),
                manifest.name,
                manifest.version
            ));
        }
        if manifest.component.contains(['/', '\\']) {
            return Err(format!(
                "{}/plugin.yaml: component must be a file next to it",
                dir.display()
            ));
        }
        let bytes = std::fs::read(dir.join(&manifest.component))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok((manifest, bytes))
    }

    /// The manifests in the folder as one hash: it changes when an approved
    /// version appears, goes or changes.
    pub fn fingerprint(&self) -> String {
        let mut manifests = Vec::new();
        for (name, _) in entries(&self.0) {
            for (version, _) in versions(&self.0.join(&name)) {
                let path = self.0.join(&name).join(&version).join("plugin.yaml");
                if let Ok(bytes) = std::fs::read(&path) {
                    manifests.push(format!(
                        "{name}/{version}:{}",
                        decyra_sdk::sha256_hex(&bytes)
                    ));
                }
            }
        }
        manifests.sort();
        decyra_sdk::sha256_hex(manifests.join("\n").as_bytes())
    }
}

/// Version folders of a plugin, with their numbers for ordering.
fn versions(dir: &Path) -> Vec<(String, (u64, u64, u64))> {
    entries(dir)
        .into_iter()
        .filter_map(|(name, _)| {
            let mut parts = name.split('.').map(|p| p.parse::<u64>().ok());
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some(Some(a)), Some(Some(b)), Some(Some(c)), None) => Some((name, (a, b, c))),
                _ => None,
            }
        })
        .collect()
}

fn entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect()
}
