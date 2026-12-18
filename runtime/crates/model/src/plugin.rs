//! Plugin spec: a WebAssembly plugin the bundle uses, pinned by version and
//! SHA-256, with the capabilities it is granted. Its blocks become steps
//! `<plugin>_<block>` (`-` as `_`), e.g. `rarity_surprise`.
//!
//! ```yaml
//! apiVersion: decyra.io/v1alpha1
//! kind: Plugin
//! metadata: {name: rarity}
//! spec:
//!   version: 1.0.0
//!   sha256: 4036582dd7410f638333cf21c191bf9819f37946b0e938b17d62e2d2941f421b
//!   grants:
//!     tables: {counts: tables/counts.json}
//!   limits: {memoryMb: 32, fuel: 50000000}
//! ```

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PluginSpec {
    /// The plugin version: exact (`1.2.0`), or a major or minor (`1`,
    /// `1.2`) for the highest approved version in the plugin folder.
    pub version: String,
    /// SHA-256 of the component. Required with `file`; with a version
    /// range it pins nothing and the folder's manifest decides.
    #[serde(default)]
    pub sha256: Option<String>,
    /// The component as a bundle file (a pointer file loads it from the
    /// artifact store by SHA-256). Without it, the server's plugin folder.
    #[serde(default)]
    pub file: Option<String>,
    /// What the plugin may reach; nothing else.
    #[serde(default)]
    pub grants: Grants,
    /// Bounds of one call: `memoryMb` (default 64), `fuel`, `timeMs`.
    #[serde(default)]
    pub limits: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Grants {
    /// Table name the plugin opens → bundle file (JSON rows by key).
    #[serde(default)]
    pub tables: BTreeMap<String, String>,
    /// Datasources it may read and write by key.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Base URLs it may call (`HttpGrant`): absolute `http`/`https`, path
    /// empty or ending in `/`.
    #[serde(default)]
    pub http: Vec<String>,
    /// Secret name the plugin asks for → value, usually `${secret:…}`.
    /// The plugin gets a handle, never the value.
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
}

/// The step name of block `block` of plugin `plugin`.
pub fn block_name(plugin: &str, block: &str) -> String {
    format!("{plugin}_{block}").replace('-', "_")
}

/// One HTTP grant: a request may go only to the same scheme, host and port,
/// under the grant's path on a segment boundary, and without user info.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpGrant {
    scheme: String,
    host: String,
    port: Option<u16>,
    /// Starts and ends with `/`.
    path: String,
}

impl HttpGrant {
    /// The grant `text`, or why it is no valid base URL.
    ///
    /// # Errors
    /// Not an absolute `http`/`https` URL with a host, with user info, a
    /// query or fragment, or a path that does not end in `/`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let url = url::Url::parse(text).map_err(|e| format!("http grant '{text}': {e}"))?;
        let refuse = |why: &str| Err(format!("http grant '{text}': {why}"));
        if !matches!(url.scheme(), "http" | "https") {
            return refuse("only http and https");
        }
        if has_user_info(&url) {
            return refuse("no user info");
        }
        if url.query().is_some() || url.fragment().is_some() {
            return refuse("no query or fragment");
        }
        if !url.path().ends_with('/') {
            return refuse("the path must be empty or end in '/'");
        }
        let Some(host) = url.host_str() else {
            return refuse("no host");
        };
        Ok(Self {
            scheme: url.scheme().to_owned(),
            host: host.to_owned(),
            port: url.port_or_known_default(),
            path: url.path().to_owned(),
        })
    }

    /// Whether this grant covers `url` (already parsed, so dot segments
    /// are resolved).
    pub fn allows(&self, url: &url::Url) -> bool {
        url.scheme() == self.scheme
            && !has_user_info(url)
            && url.host_str() == Some(self.host.as_str())
            && url.port_or_known_default() == self.port
            && url.path().starts_with(&self.path)
    }
}

fn has_user_info(url: &url::Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}
