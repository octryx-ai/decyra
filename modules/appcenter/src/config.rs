//! A signed per-tenant configuration document (e.g. model pins per
//! tenant): one entry per listed tenant with its revision and the SHA-256
//! of its values. Used only when the schema is the declared one, every
//! entry's digest recomputes over its values exactly as served, the
//! generation digest recomputes and the signature covers the generation
//! and every `tenant:revision:sha256` line; otherwise the last verified
//! generation stays. Schema, domain, source id, generation prefix and the
//! fields the digest leaves out come from the bundle (`contract.tenantConfig`).

use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};
use std::sync::Arc;

use decyra_module_tenants::{ConfigEntry, ConfigLookup};
use serde::Deserialize;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use crate::contract::TenantConfigContract;
use crate::signature;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    schema: String,
    generation: i64,
    generation_digest: String,
    tenants: Vec<Ordered>,
    signature: Option<Value>,
}

/// An object's members in the order they were served, values as served.
struct Ordered(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> Visitor<'de> for Members {
            type Value = Ordered;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry()? {
                    members.push(member);
                }
                Ok(Ordered(members))
            }
        }
        deserializer.deserialize_map(Members)
    }
}

/// A verified generation, by tenant.
pub(crate) struct ConfigTable {
    pub generation: Arc<str>,
    entries: HashMap<String, Arc<ConfigEntry>>,
}

impl ConfigTable {
    pub fn lookup(&self, tenant: &str) -> ConfigLookup {
        ConfigLookup {
            generation: Arc::clone(&self.generation),
            entry: self.entries.get(tenant).cloned(),
        }
    }
}

fn check(ok: bool, code: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(code.to_owned()) }
}

/// JSON text without the whitespace between tokens; strings, numbers
/// and escapes stay exactly as served.
fn compact(raw: &str) -> String {
    let (mut out, mut in_string, mut escaped) = (String::with_capacity(raw.len()), false, false);
    for c in raw.chars() {
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c.is_whitespace() {
            continue;
        } else {
            in_string = c == '"';
        }
        out.push(c);
    }
    out
}

/// The text an entry's digest covers: its values as compact JSON in the
/// served order, without the identity and the unsigned fields.
fn canonical(values: &[&(String, Box<RawValue>)]) -> Result<String, String> {
    let mut text = String::from("{");
    for (i, (key, value)) in values.iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        text.push_str(&serde_json::to_string(key).map_err(|e| e.to_string())?);
        text.push(':');
        text.push_str(&compact(value.get()));
    }
    text.push('}');
    Ok(text)
}

/// One entry, checked against its digest.
fn entry(members: &Ordered, unsigned: &[String]) -> Result<ConfigEntry, String> {
    let field = |name: &str| members.0.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    let parse = |name: &str| -> Option<Value> { serde_json::from_str(field(name)?.get()).ok() };
    let tenant = parse("tenantId").and_then(|v| v.as_str().map(str::to_owned));
    let revision = parse("revision")
        .and_then(|v| v.as_i64())
        .filter(|r| *r > 0);
    let sha256 = parse("sha256").and_then(|v| v.as_str().map(str::to_owned));
    let (Some(tenant), Some(revision), Some(sha256)) = (tenant, revision, sha256) else {
        return Err("malformed_tenant_entry".into());
    };
    let identity = ["tenantId", "revision", "sha256"];
    let (mut covered, mut values, mut rest) = (Vec::new(), Map::new(), Map::new());
    for member in &members.0 {
        let (key, raw) = member;
        if identity.contains(&key.as_str()) {
            continue;
        }
        let value: Value = serde_json::from_str(raw.get()).map_err(|e| e.to_string())?;
        if unsigned.contains(key) {
            rest.insert(key.clone(), value);
        } else {
            covered.push(member);
            values.insert(key.clone(), value);
        }
    }
    let digest = decyra_sdk::sha256_hex(canonical(&covered)?.as_bytes());
    check(digest == sha256, "tenant_sha256_mismatch")?;
    Ok(ConfigEntry {
        tenant,
        revision,
        sha256,
        values,
        unsigned: rest,
    })
}

/// `tenant:revision:sha256`, as the signature covers an entry.
fn line(e: &ConfigEntry) -> String {
    format!("{}:{}:{}", e.tenant, e.revision, e.sha256)
}

/// The generation digest over the entries (by tenant) and, for a scoped
/// client, its scope.
fn generation_digest(
    contract: &TenantConfigContract,
    generation: i64,
    entries: &BTreeMap<String, ConfigEntry>,
    scope: Option<&[String]>,
) -> Result<String, String> {
    let framed: Vec<String> = (entries.values())
        .map(|e| format!("{}:{}", line(e), e.revision))
        .collect();
    let (prefix, source) = (&contract.generation_hash_prefix, &contract.source_id);
    let mut frame = format!("{prefix}\n{source}\n{generation}\n{}", framed.join("\n"));
    if let Some(scope) = scope {
        let mut keys = scope.to_vec();
        keys.sort();
        let keys = serde_json::to_string(&keys).map_err(|e| e.to_string())?;
        let _ = write!(frame, "\ntenant-scope:{keys}");
    }
    Ok(decyra_sdk::sha256_hex(frame.as_bytes()))
}

/// Parses and verifies a document; any failure is refused. `scope` is the
/// tenant scope of a scoped client, which the generation digest covers.
pub(crate) fn verify(
    document: &[u8],
    pinned: &BTreeMap<String, String>,
    contract: &TenantConfigContract,
    scope: Option<&[String]>,
) -> Result<ConfigTable, String> {
    let doc: Document =
        serde_json::from_slice(document).map_err(|e| format!("tenant config: {e}"))?;
    check(doc.schema == contract.schema, "unsupported_schema")?;
    let mut entries = BTreeMap::new();
    for members in &doc.tenants {
        let entry = entry(members, &contract.unsigned_fields)?;
        let tenant = entry.tenant.clone();
        check(entries.insert(tenant, entry).is_none(), "duplicate_tenant")?;
    }
    let digest = generation_digest(contract, doc.generation, &entries, scope)?;
    check(
        digest == doc.generation_digest,
        "generation_digest_mismatch",
    )?;
    let lines = entries.values().map(line).collect();
    let domain = &contract.signature_domain;
    let signature = doc.signature.as_ref();
    signature::verify_lines(signature, domain, &doc.generation_digest, lines, pinned)?;
    Ok(ConfigTable {
        generation: Arc::from(doc.generation_digest),
        entries: (entries.into_iter())
            .map(|(k, v)| (k, Arc::new(v)))
            .collect(),
    })
}
