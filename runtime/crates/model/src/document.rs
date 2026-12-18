//! The resource envelope shared by every kind.

use std::fmt;

use serde::Deserialize;

pub const API_VERSION: &str = "decyra.io/v1alpha1";

/// One YAML document before its spec is typed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Envelope {
    pub api_version: String,
    pub kind: Kind,
    pub metadata: Metadata,
    pub spec: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
pub enum Kind {
    Block,
    Datasource,
    Entrypoint,
    Listener,
    ListUse,
    Metrics,
    Pipeline,
    Plugin,
    Script,
    TestSuite,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Metadata {
    pub name: String,
}

/// Where a resource was declared; used in diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub file: String,
    pub document: usize,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (document {})", self.file, self.document + 1)
    }
}

/// A typed resource with its name and origin.
#[derive(Debug, Clone)]
pub struct Resource<S> {
    pub name: String,
    pub origin: Origin,
    pub spec: S,
}

/// Names are DNS-label-like so they are safe in paths, metrics and table names.
pub(crate) fn is_valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}
