//! One entry of a list, how a value is compared with its keys, and where
//! the current generation comes from.

use std::sync::Arc;

use serde::Deserialize;

use crate::index::ListIndex;

#[derive(Debug, Clone, PartialEq)]
pub struct ListEntry {
    pub list: String,
    /// `None`: the entry applies to every tenant.
    pub tenant: Option<String>,
    pub key_type: String,
    pub key: String,
    /// Further key fields of an entry with several (key type, key); a
    /// check hits the entry through any of its fields, or through all
    /// with `allFields`.
    pub also: Vec<(String, String)>,
    pub risk_level: Option<String>,
    pub tags: Vec<String>,
    /// Epoch seconds; `valid_to` is exclusive.
    pub valid_from: Option<i64>,
    pub valid_to: Option<i64>,
    /// The version of the entry's list in its generation, if the source
    /// names one.
    pub list_version: Option<String>,
    pub id: String,
    /// Where the entry comes from, e.g. a case or a feed (optional).
    pub source: Option<String>,
    /// Why it is listed (optional).
    pub reason: Option<String>,
}

impl ListEntry {
    /// Every key field: the first (`key_type`, `key`), then `also`.
    pub fn fields(&self) -> impl Iterator<Item = (&str, &str)> {
        let first = (self.key_type.as_str(), self.key.as_str());
        let also = self.also.iter().map(|(t, k)| (t.as_str(), k.as_str()));
        std::iter::once(first).chain(also)
    }
}

/// How a value is compared with the keys of one key type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Match {
    /// The key equals the value.
    Exact,
    /// The key is a prefix of the value, e.g. a card number range.
    Prefix,
    /// The key is a part of the value (substring), e.g. a merchant name.
    Contains,
    /// The key is an IP network (`198.51.100.0/24`) or address that
    /// contains the value.
    Cidr,
    /// The key is a range `FROM..TO` (inclusive) of IPv4 or IPv6
    /// addresses or of numbers that holds the value.
    Range,
}

/// Delivers the current list generation, e.g. from an authoring system.
pub trait ListSource: Send + Sync {
    /// Fails while the source has no verified generation.
    fn current(&self) -> Result<Arc<ListIndex>, String>;
}
