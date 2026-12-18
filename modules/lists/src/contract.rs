//! The list contract of a list folder (`docs/concepts/lists.md`): what a
//! list declares about itself in `manifest.json`, and the manifest. The
//! entry fields are those of `ListEntry`; any source maps onto them.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::index::Match;
use crate::normalize::Normalize;

/// The manifest's file name in a list folder.
pub const MANIFEST: &str = "manifest.json";
/// The detached signature over the manifest.
pub const SIGNATURE: &str = "manifest.sig";

/// What a list is for; `decyra lists check` compares allow with block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Block,
    Allow,
    Risk,
}

/// What a key must look like, checked by `decyra lists check`: declared
/// by the list (`format`) or configured per key type (`crate::policy`); a
/// key type's name never implies one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// An IP address or network.
    Cidr,
    /// Digits only, of a configured length (`{digits: {min, max, broadBelow}}`).
    Digits(crate::policy::Digits),
    /// A range `FROM..TO` of IPv4 or IPv6 addresses or of numbers.
    Range,
    /// Any other key, e.g. an e-mail address or an id.
    Entity,
}

/// One list as the manifest declares it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ListMeta {
    /// The list file in the folder (`<name>.csv` or `<name>.json`).
    pub file: String,
    /// SHA-256 of the file (hex); required with `requireDigests` or a signature.
    pub sha256: Option<String>,
    pub kind: Option<Kind>,
    /// The key type of rows that name none.
    pub key_type: Option<String>,
    /// How every key type of the list is matched when a check sets no
    /// `match`; a check's own `match` wins.
    #[serde(rename = "match")]
    pub how: Option<Match>,
    /// How values and keys are normalized when a check sets no
    /// `normalize`; a check's own `normalize` (also `[]`) wins.
    #[serde(default)]
    pub normalize: Vec<Normalize>,
    pub format: Option<Format>,
    /// Formats by key type from the source's configuration (`crate::policy`),
    /// for key types the list's `format` and `match` leave open.
    #[serde(skip)]
    pub key_formats: BTreeMap<String, Format>,
    /// The validity of rows that name none (RFC 3339, `validTo` exclusive).
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
}

impl ListMeta {
    /// The format a key must have: declared by the list, configured for its
    /// key type, implied by the match, else `entity`.
    pub fn format(&self, key_type: &str) -> Format {
        match (self.format, self.key_formats.get(key_type), self.how) {
            (Some(format), _, _) | (None, Some(&format), _) => format,
            (None, None, Some(Match::Cidr)) => Format::Cidr,
            (None, None, Some(Match::Range)) => Format::Range,
            _ => Format::Entity,
        }
    }
}

/// `manifest.json`: the lists of the folder by name.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Manifest {
    pub schema_version: u32,
    pub lists: BTreeMap<String, ListMeta>,
}

/// A list that still declares the removed `format: bin` is refused with its
/// replacement (a key format is explicit, never implied by a name).
fn removed_formats(bytes: &[u8]) -> Result<(), String> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Ok(()); // the typed parse names the problem
    };
    let lists = value.get("lists").and_then(serde_json::Value::as_object);
    for (name, list) in lists.into_iter().flatten() {
        if list.get("format").and_then(serde_json::Value::as_str) == Some("bin") {
            return Err(format!(
                "{MANIFEST}: list '{name}': format `bin` is removed; declare the digits explicitly, \
                 e.g. {{\"digits\": {{\"min\": 1, \"max\": 8, \"broadBelow\": 6}}}} (the former rule)"
            ));
        }
    }
    Ok(())
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        removed_formats(bytes)?;
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("{MANIFEST}: {e}"))?;
        if manifest.schema_version != 1 {
            return Err(format!("{MANIFEST}: unsupported schemaVersion"));
        }
        Ok(manifest)
    }
}
