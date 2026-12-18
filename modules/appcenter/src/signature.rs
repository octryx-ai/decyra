//! The Ed25519 signature over a rule wire v2 generation
//! (RUNTIME-RULE-SIGNATURE-V1): who produced it. The keys are pinned in the
//! configuration by key id; several at once allow a rotation. The signed
//! text starts with the domain the bundle declares (`contract`).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::manifest::{at, int};

/// The signed text: domain, key id, scope, snapshot and generation digests,
/// then `rule_set:version:decidesHash` per head by rule set.
fn message(domain: &str, key_id: &str, manifest: &Value, heads: &[Value]) -> String {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut lines = vec![
        domain.to_owned(),
        key_id.to_owned(),
        text(at(manifest, "tenantScope").and_then(|s| at(s, "digest"))),
        text(at(manifest, "snapshotDigest")),
        text(at(manifest, "generationDigest")),
    ];
    let mut ordered: Vec<(i64, String)> = heads
        .iter()
        .map(|h| {
            let id = int(at(h, "rule_set")).unwrap_or(0);
            let version = int(at(h, "version")).unwrap_or(0);
            (id, format!("{id}:{version}:{}", text(at(h, "decidesHash"))))
        })
        .collect();
    ordered.sort_by_key(|(id, _)| *id);
    lines.extend(ordered.into_iter().map(|(_, line)| line));
    lines.join("\n")
}

/// Checks `manifest.signature` of a rule generation against the pinned
/// public keys (hex, by key id).
pub(crate) fn verify(
    manifest: &Value,
    heads: &[Value],
    pinned: &BTreeMap<String, String>,
    domain: &str,
) -> Result<(), String> {
    decyra_sdk::signed::verify(at(manifest, "signature"), pinned, |key_id| {
        message(domain, key_id, manifest, heads)
    })
}

/// Signed pull documents (tenants, lists): domain, key id, generation
/// digest, then the lines in byte order.
pub(crate) use decyra_sdk::signed::verify_lines;
