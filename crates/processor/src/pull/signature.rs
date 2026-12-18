//! Ed25519 signatures of the authoring system's runtime port (releases and
//! plugins), checked against the pinned key ring `DECYRA_PULL_KEYS`.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use base64::Engine as _;
use serde::Deserialize;

/// `{alg, keyId, value}`: the signature part of a signed answer.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Signature {
    pub alg: String,
    pub key_id: String,
    pub value: String,
}

impl Signature {
    /// `message` is signed by the pinned key `key_id` (hex by key id in
    /// `keys`) with Ed25519; anything else is `signature_mismatch` or an
    /// unpinned key.
    pub fn verify(&self, keys: &BTreeMap<String, String>, message: &str) -> Result<()> {
        use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
        let key = keys.get(&self.key_id).filter(|_| self.alg == "Ed25519");
        let key = key.with_context(|| format!("unpinned or unsupported key '{}'", self.key_id))?;
        let key = (0..key.len() / 2)
            .map(|i| u8::from_str_radix(key.get(2 * i..2 * i + 2).unwrap_or("x"), 16))
            .collect::<Result<Vec<u8>, _>>()
            .with_context(|| format!("key '{}' is not hex", self.key_id))?;
        let value = base64::engine::general_purpose::STANDARD
            .decode(&self.value)
            .map_err(|_| anyhow::anyhow!("signature_mismatch"))?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(message.as_bytes(), &value)
            .map_err(|_| anyhow::anyhow!("signature_mismatch"))
    }
}
