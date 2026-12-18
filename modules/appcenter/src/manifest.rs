//! Checks of the rule wire v2 that need no rule content: the declared
//! versions of a snapshot and its publication manifest. Every failure is the
//! contract's error code; anything missing or unknown is refused.

use serde_json::{Value, json};

use crate::contract::RulesContract;
use crate::wire;

/// The JSON value at `key` of an object.
pub(crate) fn at<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}

/// A JSON integer (not a float, not a boolean).
pub(crate) fn int(value: Option<&Value>) -> Option<i64> {
    value.filter(|v| v.is_i64() || v.is_u64())?.as_i64()
}

/// A digest field: present and not blank, then 64 lowercase hex characters.
pub(crate) fn digest<'a>(value: Option<&'a Value>, name: &str) -> Result<&'a str, String> {
    match value.and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => {
            if wire::is_digest(s) {
                Ok(s)
            } else {
                Err(format!("invalid_{name}_hash"))
            }
        }
        _ => Err(format!("missing_{name}_hash")),
    }
}

const VERSIONS: [(&str, &str); 8] = [
    ("schemaVersion", "schema_version"),
    ("hashAlgorithm", "hash_algorithm"),
    ("listHashVersion", "list_hash_version"),
    ("scoreBoundsHashVersion", "score_bounds_hash_version"),
    ("decidesHashVersion", "decides_hash_version"),
    ("snapshotHashVersion", "snapshot_hash_version"),
    ("generationHashVersion", "generation_hash_version"),
    ("publicationManifestVersion", "publication_manifest_version"),
];

fn supported(field: &str) -> Value {
    match field {
        "schemaVersion" | "decidesHashVersion" => json!(2),
        "hashAlgorithm" => json!("SHA-256"),
        _ => json!(1),
    }
}

/// The version declaration every snapshot carries.
pub(crate) fn versions(document: &Value) -> Result<(), String> {
    for (field, code) in VERSIONS {
        match at(document, field) {
            None | Some(Value::Null) => return Err(format!("missing_{code}")),
            Some(v) if *v != supported(field) => return Err(format!("unsupported_{code}")),
            Some(_) => {}
        }
    }
    Ok(())
}

fn version(manifest: &Value, field: &str, code: &str, expected: i64) -> Result<(), String> {
    match at(manifest, field) {
        None | Some(Value::Null) => Err(format!("missing_{code}")),
        v if int(v) == Some(expected) => Ok(()),
        _ => Err(format!("unsupported_{code}")),
    }
}

fn check(ok: bool, code: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(code.to_owned()) }
}

/// The pinned identities: producer, evaluator, hash versions. Answers the
/// core release the generation names.
fn identities<'m>(manifest: &'m Value, contract: &RulesContract) -> Result<&'m str, String> {
    version(manifest, "manifestVersion", "manifest_version", 1)?;
    version(
        manifest,
        "wireSchemaVersion",
        "manifest_wire_schema_version",
        2,
    )?;
    let pinned = |v: Option<&Value>, expected: Value, code: &str| check(v == Some(&expected), code);
    pinned(
        at(manifest, "sourceId"),
        json!(contract.source_id),
        "unsupported_source_id",
    )?;
    let engine = at(manifest, "engine").unwrap_or(&Value::Null);
    let field = |key| at(engine, key);
    pinned(field("id"), json!(wire::ENGINE_ID), "unsupported_engine_id")?;
    pinned(
        field("contractVersion"),
        json!(1),
        "unsupported_engine_contract",
    )?;
    pinned(
        field("ruleSchemaVersion"),
        json!(1),
        "unsupported_rule_schema",
    )?;
    let core_release = field("coreRelease")
        .and_then(Value::as_str)
        .filter(|release| wire::CORE_RELEASES.contains(release))
        .ok_or("unsupported_core_release")?;
    let hashes = json!({"algorithm": "SHA-256", "list": 1, "scoreBounds": 1,
                        "decides": 2, "snapshot": 1, "generation": 1});
    pinned(
        at(manifest, "hashes"),
        hashes,
        "unsupported_manifest_hash_versions",
    )?;
    Ok(core_release)
}

/// The publication manifest: versions, pinned identities, tenant scope and
/// the generation digest recomputed from the snapshot digest and the scope.
pub(crate) fn verify(manifest: &Value, contract: &RulesContract) -> Result<(), String> {
    let core_release = identities(manifest, contract)?;
    let scope = at(manifest, "tenantScope").unwrap_or(&Value::Null);
    let kind = at(scope, "kind") == Some(&json!("legacy-tenant-id-set"));
    check(kind, "unsupported_tenant_scope")?;
    let tenants = tenants(at(scope, "tenants")).ok_or("invalid_tenant_scope")?;
    let announced = digest(at(scope, "digest"), "tenant_scope")?;
    check(
        announced == wire::tenant_scope(contract, &tenants),
        "tenant_scope_hash_mismatch",
    )?;
    let snapshot = digest(at(manifest, "snapshotDigest"), "snapshot")?;
    let generation = digest(at(manifest, "generationDigest"), "generation")?;
    check(
        generation == wire::generation(contract, snapshot, announced, core_release),
        "generation_hash_mismatch",
    )?;
    let id = json!(format!("sha256:{generation}"));
    check(
        at(manifest, "generationId") == Some(&id),
        "generation_id_mismatch",
    )
}

/// Distinct integer tenant ids.
fn tenants(value: Option<&Value>) -> Option<Vec<i64>> {
    let ids: Vec<i64> = value?
        .as_array()?
        .iter()
        .map(|v| int(Some(v)))
        .collect::<Option<_>>()?;
    let mut distinct = ids.clone();
    distinct.sort_unstable();
    distinct.dedup();
    (distinct.len() == ids.len()).then_some(ids)
}
