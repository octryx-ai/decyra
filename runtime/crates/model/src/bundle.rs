//! A loaded, validated set of resources plus the files they reference.

use std::collections::BTreeMap;

use crate::block::BlockSpec;
use crate::datasource::DatasourceSpec;
use crate::document::Resource;
use crate::entrypoint::EntrypointSpec;
use crate::metrics::{Family, MetricsSpec};
use crate::pipeline::PipelineSpec;
use crate::script::ScriptSpec;

pub type Resources<S> = BTreeMap<String, Resource<S>>;

#[derive(Debug, Clone, Default)]
pub struct Bundle {
    /// sha256 over all file paths and contents; identifies the revision.
    pub digest: String,
    /// sha256 over the meaning: the same when only formatting changes
    /// (`crate::identity`).
    pub identity: String,
    /// Positions of the YAML files by path, for diagnostics.
    pub sources: BTreeMap<String, crate::gate::SourceMap>,
    pub datasources: Resources<DatasourceSpec>,
    pub entrypoints: Resources<EntrypointSpec>,
    pub pipelines: Resources<PipelineSpec>,
    pub scripts: Resources<ScriptSpec>,
    /// Building blocks by `name@version`.
    pub blocks: Resources<BlockSpec>,
    /// WebAssembly plugins by name, with their grants.
    pub plugins: Resources<crate::plugin::PluginSpec>,
    /// The lists the server uses, by source (at most one `ListUse`).
    pub list_uses: Resources<crate::listuse::ListUseSpec>,
    /// How the request port speaks HTTP (at most one `Listener`).
    pub listeners: Resources<crate::listener::ListenerSpec>,
    /// Declared metric families (`metric` nodes with `family`).
    pub metrics: Resources<MetricsSpec>,
    /// Saved test cases (`decyra test`, the workbench).
    pub test_suites: Resources<crate::testsuite::TestSuiteSpec>,
    /// Non-YAML text files by bundle-relative path (scripts, schemas).
    pub files: BTreeMap<String, String>,
    /// Files that are not UTF-8 text (models, tables), by path.
    pub binaries: BTreeMap<String, Vec<u8>>,
    /// Files that were pointers in the bundle, by path; their content is in
    /// `files` or `binaries` like any other.
    pub artifacts: BTreeMap<String, crate::pointer::Pointer>,
}

impl Bundle {
    pub fn file(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    /// The content of any file, text or binary.
    pub fn bytes(&self, path: &str) -> Option<&[u8]> {
        self.files
            .get(path)
            .map(String::as_bytes)
            .or_else(|| self.binaries.get(path).map(Vec::as_slice))
    }

    /// A declared metric family by name (unique once the bundle is validated).
    pub fn metric_family(&self, name: &str) -> Option<&Family> {
        self.metrics
            .values()
            .find_map(|m| m.spec.families.get(name))
    }

    /// Source of a script resource; present once the bundle is validated.
    pub fn script_source(&self, name: &str) -> Option<&str> {
        self.scripts.get(name).and_then(|s| self.file(&s.spec.file))
    }
}
