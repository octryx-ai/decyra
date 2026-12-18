//! WebAssembly plugins: components with a typed WIT contract
//! (`decyra:plugin@1`, `wit/plugin/`), delivered apart from this binary.
//!
//! A bundle declares the plugins it uses (`kind: Plugin`): name, version,
//! SHA-256 pin, grants and limits. The component comes from the bundle
//! (`file`, which may be a pointer the artifact store resolves by SHA-256)
//! or from the server's plugin folder (`DECYRA_PLUGIN_DIR`). Each revision
//! loads them anew, so a new bundle or a new approved version in the folder
//! takes effect without a restart; compiled code and tables are shared.
//!
//! Every block of a plugin becomes a step `<plugin>_<block>` with the
//! contract the component describes. A component may import only the
//! capabilities its grants allow, or it is refused at load.

mod bindings;
mod contract;
mod folder;
mod host;
mod instance;
mod manifest;
mod node;
mod tables;
mod value;

use std::path::PathBuf;
use std::sync::Arc;

use decyra_model::Bundle;
use decyra_model::plugin::{HttpGrant, PluginSpec, block_name};
use decyra_sdk::{BlockProvider, ProvidedBlock};

use crate::limits::Limits;
use folder::Folder;
use host::Access;
use instance::Plugin;
use manifest::{Manifest, check_manifest};
use node::PluginBlock;
use tables::Table;

pub(crate) struct Provider {
    folder: Option<Folder>,
}

impl Provider {
    /// With the plugin folder `DECYRA_PLUGIN_DIR`, if set.
    pub fn from_env() -> Self {
        Self::new(std::env::var_os("DECYRA_PLUGIN_DIR").map(PathBuf::from))
    }

    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            folder: dir.map(Folder::new),
        }
    }

    fn load(
        &self,
        name: &str,
        spec: &PluginSpec,
        bundle: &Bundle,
    ) -> Result<Vec<ProvidedBlock>, String> {
        let (bytes, manifest) = self.component(name, spec, bundle)?;
        let limits: Limits =
            decyra_sdk::parse_config(&spec.limits).map_err(|e| format!("limits: {e}"))?;
        let plugin = Arc::new(Plugin::load(&bytes, &granted(spec), limits)?);
        if let Some(manifest) = &manifest {
            check_manifest(manifest, &plugin)?;
        }
        let access = access(spec, bundle)?;
        let blocks = plugin.blocks.iter().enumerate().map(|(index, wit)| {
            let contract = contract::of(&block_name(name, &wit.name), wit);
            let node = PluginBlock {
                plugin: Arc::clone(&plugin),
                index: u32::try_from(index).unwrap_or(u32::MAX),
                contract: contract.clone(),
                limits,
                access: Access {
                    tables: access.tables.clone(),
                    sources: Vec::new(),
                    http: access.http.clone(),
                    secrets: access.secrets.clone(),
                },
                sources: spec.grants.sources.clone(),
            };
            (contract, Arc::new(node) as Arc<dyn decyra_sdk::NodeType>)
        });
        Ok(blocks.collect())
    }

    /// The component bytes, pinned: from the bundle, or from the folder
    /// with its manifest.
    fn component(
        &self,
        name: &str,
        spec: &PluginSpec,
        bundle: &Bundle,
    ) -> Result<(Vec<u8>, Option<Manifest>), String> {
        let (bytes, manifest) = if let Some(file) = &spec.file {
            let bytes = bundle
                .bytes(file)
                .ok_or_else(|| format!("file '{file}' not found"))?;
            (bytes.to_vec(), None)
        } else {
            let folder =
                (self.folder.as_ref()).ok_or("no plugin folder (DECYRA_PLUGIN_DIR) and no file")?;
            let (manifest, bytes) = folder.find(name, &spec.version)?;
            (bytes, Some(manifest))
        };
        let actual = decyra_sdk::sha256_hex(&bytes);
        let pins = spec
            .sha256
            .iter()
            .chain(manifest.as_ref().map(|m| &m.sha256));
        if let Some(pin) = pins
            .into_iter()
            .find(|pin| !pin.eq_ignore_ascii_case(&actual))
        {
            return Err(format!(
                "the component has sha256 {actual}, not the pinned {pin}"
            ));
        }
        Ok((bytes, manifest))
    }
}

/// The capability interfaces the grants allow the component to import.
fn granted(spec: &PluginSpec) -> Vec<&'static str> {
    let grants = &spec.grants;
    let mut granted = vec!["math"];
    let pairs = [
        ("tables", !grants.tables.is_empty()),
        ("source", !grants.sources.is_empty()),
        ("http", !grants.http.is_empty()),
        // HTTP names the secret type, so it may import the interface.
        (
            "secret",
            !grants.secrets.is_empty() || !grants.http.is_empty(),
        ),
    ];
    granted.extend(
        pairs
            .into_iter()
            .filter(|(_, on)| *on)
            .map(|(name, _)| name),
    );
    granted
}

/// Tables (shared, loaded once per content), HTTP grants and secrets.
fn access(spec: &PluginSpec, bundle: &Bundle) -> Result<Access, String> {
    let mut tables = Vec::with_capacity(spec.grants.tables.len());
    for (name, file) in &spec.grants.tables {
        let bytes = bundle
            .bytes(file)
            .ok_or_else(|| format!("table file '{file}' not found"))?;
        tables.push((
            name.clone(),
            Table::shared(bytes).map_err(|e| format!("table '{file}': {e}"))?,
        ));
    }
    Ok(Access {
        tables,
        sources: Vec::new(),
        http: (spec.grants.http.iter())
            .map(|g| HttpGrant::parse(g))
            .collect::<Result<_, _>>()?,
        secrets: spec
            .grants
            .secrets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    })
}

impl BlockProvider for Provider {
    fn kind(&self) -> &'static str {
        "plugin"
    }

    fn blocks(&self, bundle: &Bundle) -> Result<Vec<ProvidedBlock>, String> {
        let mut blocks = Vec::new();
        for (name, plugin) in &bundle.plugins {
            blocks.extend(
                self.load(name, &plugin.spec, bundle)
                    .map_err(|e| format!("plugin '{name}': {e}"))?,
            );
        }
        Ok(blocks)
    }

    fn fingerprint(&self) -> String {
        self.folder
            .as_ref()
            .map_or_else(String::new, Folder::fingerprint)
    }
}
