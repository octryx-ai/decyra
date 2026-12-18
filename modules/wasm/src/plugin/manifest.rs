//! `plugin.yaml` as far as the host checks it (the SDK owns the format):
//! the manifest must describe what the component says about itself.

use serde::Deserialize;

use super::instance::{self, Plugin};

/// The parts of `plugin.yaml` the host checks (the SDK owns the format).
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Manifest {
    pub name: String,
    pub version: String,
    pub wit: String,
    pub component: String,
    pub sha256: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub blocks: Vec<ManifestBlock>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ManifestBlock {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub inputs: Vec<ManifestPort>,
    #[serde(default)]
    pub outputs: Vec<ManifestPort>,
    #[serde(default)]
    pub params: Vec<ManifestPort>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ManifestPort {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub optional: bool,
}

/// The manifest must describe what the component says about itself.
pub(crate) fn check_manifest(manifest: &Manifest, plugin: &Plugin) -> Result<(), String> {
    let major = manifest
        .wit
        .strip_prefix("decyra:plugin@")
        .and_then(|v| v.split('.').next());
    if major != Some(&instance::WIT.0.to_string()) {
        return Err(format!(
            "manifest WIT '{}' is not decyra:plugin@{}",
            manifest.wit,
            instance::WIT.0
        ));
    }
    let mut capabilities = manifest.capabilities.clone();
    capabilities.sort();
    if capabilities != plugin.imports {
        return Err(format!(
            "the manifest lists capabilities {capabilities:?}, the component imports {:?}",
            plugin.imports
        ));
    }
    let described: Vec<String> = plugin.blocks.iter().map(shape::of_wit).collect();
    let declared: Vec<String> = manifest.blocks.iter().map(shape::of_manifest).collect();
    if described != declared {
        return Err(format!(
            "the manifest's blocks {declared:?} differ from the component's {described:?}"
        ));
    }
    Ok(())
}

mod shape {
    //! A block's contract as one comparable line: names, versions, kinds.
    use super::super::bindings::{ValueKind, WitContract, WitPort};
    use super::{ManifestBlock, ManifestPort};

    fn kind(kind: ValueKind) -> &'static str {
        match kind {
            ValueKind::Number => "number",
            ValueKind::Text => "text",
            ValueKind::Boolean => "boolean",
            ValueKind::List => "list",
            ValueKind::Vector => "vector",
            ValueKind::Record => "record",
            ValueKind::Any => "any",
        }
    }

    fn line(name: &str, version: &str, ports: [Vec<String>; 3]) -> String {
        let [inputs, outputs, params] = ports.map(|p| p.join(","));
        format!("{name}@{version}({inputs})->({outputs})[{params}]")
    }

    pub fn of_wit(c: &WitContract) -> String {
        let ports = |ps: &[WitPort]| {
            ps.iter()
                .map(|p| format!("{}:{}:{}", p.name, kind(p.kind), p.optional))
                .collect()
        };
        line(
            &c.name,
            &c.version,
            [ports(&c.inputs), ports(&c.outputs), ports(&c.params)],
        )
    }

    pub fn of_manifest(b: &ManifestBlock) -> String {
        let ports = |ps: &[ManifestPort]| {
            ps.iter()
                .map(|p| format!("{}:{}:{}", p.name, p.kind, p.optional))
                .collect()
        };
        line(
            &b.name,
            &b.version,
            [ports(&b.inputs), ports(&b.outputs), ports(&b.params)],
        )
    }
}
