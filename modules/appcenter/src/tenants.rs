//! The tenant enrichment table (RUNTIME-TENANT-CONTRACT-V1, signed pull v1):
//! one row per alias with every value already resolved. A generation is used
//! only when its versions are the pinned ones, both digests recompute and
//! the signature covers every row; otherwise the last verified one stays.
//! Signature domain, source id and hash prefixes come from the bundle
//! (`contract.tenants`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use decyra_module_tenants::{Lookup, TenantRow, TenantValue};
use serde::Deserialize;
use serde_json::Value;

use crate::contract::{TenantsContract, prefix};
use crate::frame::Frame;
use crate::manifest::at;
use crate::signature;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    schema_version: i64,
    hash_algorithm: String,
    row_hash_version: i64,
    generation_hash_version: i64,
    manifest_version: i64,
    key_column: String,
    properties: Vec<Property>,
    rows: Vec<Row>,
    row_digest: String,
    generation_digest: String,
    manifest: Value,
}

#[derive(Deserialize)]
struct Property {
    key: String,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    cardinality: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    alias_key: String,
    withheld: bool,
    reason: Option<String>,
    tenant_key: Option<String>,
    reference_key: Option<String>,
    legacy_tenant_id: Option<i64>,
    tenant_name: Option<String>,
    #[serde(default)]
    values: BTreeMap<String, Wire>,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Wire {
    Empty,
    Set {
        value: Option<String>,
        values: Option<Vec<String>>,
    },
}

/// A verified generation, by alias.
pub(crate) struct TenantTable {
    pub generation: Arc<str>,
    rows: HashMap<String, Arc<TenantRow>>,
    /// Property keys and whether they hold several values.
    pub properties: Vec<(String, bool)>,
}

impl TenantTable {
    pub fn aliases(&self) -> Vec<String> {
        let mut aliases: Vec<String> = self.rows.keys().cloned().collect();
        aliases.sort();
        aliases
    }

    pub fn lookup(&self, alias: &str) -> Lookup {
        Lookup {
            generation: Arc::clone(&self.generation),
            row: self.rows.get(alias).cloned(),
            origins: None,
            ancestors: None,
        }
    }
}

fn check(ok: bool, code: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(code.to_owned()) }
}

/// The document has the pinned versions.
fn check_versions(doc: &Document) -> Result<(), String> {
    check(doc.schema_version == 1, "unsupported_schema_version")?;
    check(
        doc.hash_algorithm == "SHA-256",
        "unsupported_hash_algorithm",
    )?;
    check(doc.row_hash_version == 2, "unsupported_row_hash_version")?;
    check(
        doc.generation_hash_version == 1,
        "unsupported_generation_hash_version",
    )?;
    check(doc.manifest_version == 1, "unsupported_manifest_version")?;
    check(doc.key_column == "aliasKey", "unsupported_key_column")
}

/// Parses and verifies a snapshot document; any failure is refused.
pub(crate) fn verify(
    document: &[u8],
    pinned: &BTreeMap<String, String>,
    contract: &TenantsContract,
) -> Result<TenantTable, String> {
    let doc: Document = serde_json::from_slice(document).map_err(|e| format!("tenants: {e}"))?;
    check_versions(&doc)?;
    let announced = |key| at(&doc.manifest, key).and_then(Value::as_str);
    check(
        announced("rowDigest") == Some(&doc.row_digest),
        "manifest_row_digest_mismatch",
    )?;
    check(
        announced("generationDigest") == Some(&doc.generation_digest),
        "manifest_generation_digest_mismatch",
    )?;
    let rows = digest_rows(&doc, &prefix(&contract.row_digest_hash_prefix));
    check(rows == doc.row_digest, "row_digest_mismatch")?;
    let mut generation = Frame::new(&prefix(&contract.generation_hash_prefix));
    generation
        .text(&contract.source_id)
        .i32(1)
        .i32(2)
        .i32(1)
        .i32(1)
        .digest(&rows);
    check(
        generation.finish() == doc.generation_digest,
        "generation_digest_mismatch",
    )?;
    let row_prefix = prefix(&contract.row_hash_prefix);
    let lines = doc.rows.iter().map(|r| row_hash(&row_prefix, r)).collect();
    let signed = at(&doc.manifest, "signature");
    let domain = &contract.signature_domain;
    signature::verify_lines(signed, domain, &doc.generation_digest, lines, pinned)?;
    table(&doc)
}

fn values(frame: &mut Frame, values: &BTreeMap<String, Wire>) {
    frame.count(values.len());
    for (key, value) in values {
        frame.text(key);
        match value {
            Wire::Empty => {
                frame.flag(false);
            }
            Wire::Set {
                values: Some(many), ..
            } => {
                frame.flag(true).flag(true).count(many.len());
                for member in many {
                    frame.text(member);
                }
            }
            Wire::Set { value, .. } => {
                frame
                    .flag(true)
                    .flag(false)
                    .text(value.as_deref().unwrap_or_default());
            }
        }
    }
}

fn row(frame: &mut Frame, row: &Row) {
    frame
        .text(&row.alias_key)
        .flag(row.withheld)
        .optional_text(row.reason.as_deref())
        .text(row.tenant_key.as_deref().unwrap_or_default())
        .optional_text(row.reference_key.as_deref())
        .optional_i64(row.legacy_tenant_id)
        .text(row.tenant_name.as_deref().unwrap_or_default());
    values(frame, &row.values);
}

fn row_hash(prefix: &[u8], r: &Row) -> String {
    let mut frame = Frame::new(prefix);
    row(&mut frame, r);
    frame.finish()
}

fn digest_rows(doc: &Document, prefix: &[u8]) -> String {
    let mut frame = Frame::new(prefix);
    frame.count(doc.properties.len());
    for p in &doc.properties {
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        frame
            .text(&p.key)
            .text(&text(&p.name))
            .text(&text(&p.kind))
            .text(&p.cardinality);
    }
    frame.count(doc.rows.len());
    doc.rows.iter().fold(&mut frame, |f, r| {
        row(f, r);
        f
    });
    frame.finish()
}

/// The rows by alias; aliases must be unique.
fn table(doc: &Document) -> Result<TenantTable, String> {
    let cardinality: HashMap<&str, &str> = doc
        .properties
        .iter()
        .map(|p| (p.key.as_str(), p.cardinality.as_str()))
        .collect();
    let mut rows = HashMap::new();
    for r in &doc.rows {
        let tenant = resolve(r, &cardinality)?;
        let duplicate = rows.insert(r.alias_key.clone(), Arc::new(tenant)).is_some();
        check(!duplicate, "duplicate_alias")?;
    }
    let properties = (doc.properties.iter())
        .map(|p| (p.key.clone(), p.cardinality == "many"))
        .collect();
    Ok(TenantTable {
        generation: Arc::from(doc.generation_digest.as_str()),
        rows,
        properties,
    })
}

/// One row; each value must name a delivered property and match its
/// cardinality, a withheld row carries none.
fn resolve(r: &Row, cardinality: &HashMap<&str, &str>) -> Result<TenantRow, String> {
    let mut values = BTreeMap::new();
    for (key, value) in &r.values {
        let value = match (value, cardinality.get(key.as_str())) {
            (Wire::Empty, Some(_)) => TenantValue::Empty,
            (
                Wire::Set {
                    value: Some(v),
                    values: None,
                },
                Some(&"one"),
            ) => TenantValue::One(v.clone()),
            (
                Wire::Set {
                    value: None,
                    values: Some(v),
                },
                Some(&"many"),
            ) if !v.is_empty() => TenantValue::Many(v.clone()),
            _ => return Err(format!("invalid_value: {} {key}", r.alias_key)),
        };
        values.insert(key.clone(), value);
    }
    check(!r.withheld || values.is_empty(), "withheld_row_with_values")?;
    Ok(TenantRow {
        alias: r.alias_key.clone(),
        withheld: r.withheld.then(|| r.reason.clone().unwrap_or_default()),
        tenant: r.tenant_key.clone().unwrap_or_default(),
        reference: r.reference_key.clone(),
        legacy_id: r.legacy_tenant_id,
        name: r.tenant_name.clone().unwrap_or_default(),
        values,
    })
}
