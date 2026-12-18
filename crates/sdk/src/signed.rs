//! Ed25519 signatures over signed documents: the keys are pinned by key id
//! in the configuration (several at once allow a rotation), the signature
//! is `{alg: "Ed25519", keyId, value: <base64>}`, and the signed text starts
//! with a domain the configuration declares, never one built in.

use std::collections::BTreeMap;

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

/// Checks a signed document whose text is `domain`, key id, `generation`,
/// then `lines` in byte order, joined by LF.
pub fn verify_lines(
    signature: Option<&Value>,
    domain: &str,
    generation: &str,
    mut lines: Vec<String>,
    pinned: &BTreeMap<String, String>,
) -> Result<(), String> {
    lines.sort_unstable();
    verify(signature, pinned, |key_id| {
        let head = [domain, key_id, generation].map(str::to_owned);
        head.into_iter()
            .chain(lines.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Checks `signature` over the text `message` builds for its key id;
/// fails with a short code (`unpinned_key_id`, `signature_mismatch`, …).
pub fn verify(
    signature: Option<&Value>,
    pinned: &BTreeMap<String, String>,
    message: impl FnOnce(&str) -> String,
) -> Result<(), String> {
    let field = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let signature = signature.filter(|s| field(s, "alg").as_deref() == Some("Ed25519"));
    let signature = signature.ok_or("missing_or_unsupported_signature")?;
    let key_id = field(signature, "keyId").unwrap_or_default();
    let key = pinned.get(&key_id).ok_or("unpinned_key_id")?;
    let key = hex(key).ok_or("invalid_pinned_key")?;
    let value = field(signature, "value").unwrap_or_default();
    let value = STANDARD.decode(value).map_err(|_| "malformed_signature")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message(&key_id).as_bytes(), &value)
        .map_err(|_| "signature_mismatch".to_owned())
}

fn hex(text: &str) -> Option<Vec<u8>> {
    text.len()
        .is_multiple_of(2)
        .then(|| {
            (0..text.len() / 2)
                .map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
                .collect()
        })
        .flatten()
}
