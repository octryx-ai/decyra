//! Datasource: a `type` handled by a module, plus that module's config, and
//! optionally a cache in front of it and encryption of its stored values.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct DatasourceSpec {
    #[serde(rename = "type")]
    pub kind: String,
    /// Reads go to this cache first; see docs/concepts/state-layer.md.
    #[serde(default)]
    pub cache: Option<CacheSpec>,
    /// `readOnly`: an input another system writes. The platform refuses
    /// every write through it, and the one-store check does not count it.
    #[serde(default)]
    pub access: Access,
    /// Stored values are encrypted; keys, versions and expiry stay plain.
    #[serde(default)]
    pub encryption: Option<EncryptionSpec>,
    /// Everything else; typed and validated by the module.
    #[serde(flatten)]
    pub config: Map<String, Value>,
}

/// What the platform may do through a datasource.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    #[default]
    ReadWrite,
    ReadOnly,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CacheSpec {
    /// The datasource holding the copies (one that offers a record cache).
    pub datasource_ref: String,
    /// How long a copy is kept at most.
    pub ttl_seconds: u64,
    /// Budget per cache call; past it the read goes to the datasource.
    pub timeout_millis: u64,
    /// After a failed cache call, the cache is skipped this long.
    pub pause_millis: u64,
}

/// Encryption of the values a state datasource stores (profiles, held
/// changes, state items). Each value keeps the name of its key, so after a
/// rotation the values written before stay readable through `oldKeys`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EncryptionSpec {
    /// Name of the key new values are encrypted with; stored with each value.
    pub key_id: String,
    /// The key bytes in base64; give them as `${secret:…}`.
    pub key: String,
    #[serde(default)]
    pub algorithm: EncryptionAlgorithm,
    /// Keys of earlier rotations by name, only for reading.
    #[serde(default)]
    pub old_keys: BTreeMap<String, OldKey>,
    /// Values stored before encryption was switched on are read as they
    /// are (default); `false` fails such a read. Every write encrypts.
    #[serde(default = "accept_plain")]
    pub accept_plain: bool,
    /// `algorithm: aes-cbc-pkcs5` encrypts new values only with this set:
    /// CBC is for reading values another system wrote (`oldKeys`).
    #[serde(default)]
    pub legacy_write: bool,
}

fn accept_plain() -> bool {
    true
}

/// A key of an earlier rotation.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OldKey {
    /// The key bytes in base64; give them as `${secret:…}`.
    pub key: String,
    #[serde(default)]
    pub algorithm: EncryptionAlgorithm,
}

/// How values are encrypted, each as one byte string.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub enum EncryptionAlgorithm {
    /// AES-256-GCM: a 12-byte nonce, then the ciphertext with its tag; a
    /// wrong key or a changed value fails the read.
    #[default]
    #[serde(rename = "aes-256-gcm")]
    Aes256Gcm,
    /// Legacy, for reading what another system wrote: AES-CBC with PKCS#5
    /// padding (key of 16, 24 or 32 bytes), a 16-byte IV, then the
    /// ciphertext, as Java's `AES/CBC/PKCS5Padding` with the IV in front
    /// writes it. Not authenticated; writes only with `legacyWrite: true`.
    #[serde(rename = "aes-cbc-pkcs5")]
    AesCbcPkcs5,
}
