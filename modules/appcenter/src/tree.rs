//! The tenant tree (`tenants/v1`): tenants as people maintain them, with
//! their own values and their aliases. Used only to say where a resolved
//! value comes from (the alias, its tenant, or an ancestor) and which
//! tenants lie above a tenant; the values
//! themselves come from the signed enrichment table. Both digests are
//! recomputed; the tree is not signed. Source id and hash prefixes come
//! from the bundle (`contract.tree`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use decyra_module_tenants::{Ancestor, Origin};
use serde::Deserialize;
use serde_json::Value;

use crate::contract::{TreeContract, prefix};
use crate::frame::Frame;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    schema_version: i64,
    hash_algorithm: String,
    tenant_hash_version: i64,
    generation_hash_version: i64,
    manifest_version: i64,
    properties: Vec<Property>,
    tenants: Vec<Tenant>,
    withheld: Vec<Withheld>,
    tenant_digest: String,
    generation_digest: String,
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
struct Tenant {
    external_key: String,
    legacy_tenant_id: Option<i64>,
    name: Option<String>,
    parent_key: Option<String>,
    reference_key: Option<String>,
    values: BTreeMap<String, Value>,
    aliases: Vec<Alias>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Alias {
    alias_key: String,
    values: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Withheld {
    external_key: String,
    reason: String,
    tenants: i32,
}

/// Where each alias's values come from, by alias and property.
pub(crate) type Origins = HashMap<String, Arc<BTreeMap<String, Origin>>>;

/// A verified tree: where each value of each alias comes from, and each
/// tenant's ancestors from the root down, by tenant key.
pub(crate) struct Tree {
    pub generation: String,
    pub origins: Origins,
    pub ancestors: HashMap<String, Arc<[Ancestor]>>,
}

fn check(ok: bool, code: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(code.to_owned()) }
}

pub(crate) fn verify(document: &[u8], contract: &TreeContract) -> Result<Tree, String> {
    let doc: Document = serde_json::from_slice(document).map_err(|e| format!("tree: {e}"))?;
    check(doc.schema_version == 1, "unsupported_schema_version")?;
    check(
        doc.hash_algorithm == "SHA-256",
        "unsupported_hash_algorithm",
    )?;
    check(
        doc.tenant_hash_version == 2,
        "unsupported_tenant_hash_version",
    )?;
    check(
        doc.generation_hash_version == 1 && doc.manifest_version == 1,
        "unsupported_version",
    )?;
    let digest = digest(&doc, &prefix(&contract.tenant_digest_hash_prefix));
    check(digest == doc.tenant_digest, "tenant_digest_mismatch")?;
    check(
        generation(&digest, contract) == doc.generation_digest,
        "generation_digest_mismatch",
    )?;
    Ok(Tree {
        origins: origins(&doc),
        ancestors: ancestors(&doc),
        generation: doc.generation_digest,
    })
}

fn generation(tenant_digest: &str, contract: &TreeContract) -> String {
    let mut generation = Frame::new(&prefix(&contract.generation_hash_prefix));
    generation
        .text(&contract.source_id)
        .i32(1)
        .i32(2)
        .i32(1)
        .i32(1)
        .digest(tenant_digest);
    generation.finish()
}

fn values(frame: &mut Frame, values: &BTreeMap<String, Value>) {
    frame.count(values.len());
    for (key, value) in values {
        frame.text(key);
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        match (
            value.get("state").and_then(Value::as_str),
            value.get("values"),
        ) {
            (Some("set"), Some(Value::Array(many))) => {
                frame.flag(true).flag(true).count(many.len());
                for member in many {
                    frame.text(&text(member));
                }
            }
            (Some("set"), _) => {
                frame.flag(true).flag(false).text(&text(&value["value"]));
            }
            _ => {
                frame.flag(false);
            }
        }
    }
}

fn digest(doc: &Document, prefix: &[u8]) -> String {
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
    frame.count(doc.tenants.len());
    for t in &doc.tenants {
        frame
            .text(&t.external_key)
            .optional_i64(t.legacy_tenant_id)
            .text(t.name.as_deref().unwrap_or_default())
            .optional_text(t.parent_key.as_deref())
            .optional_text(t.reference_key.as_deref());
        values(&mut frame, &t.values);
        frame.count(t.aliases.len());
        for a in &t.aliases {
            frame.text(&a.alias_key);
            values(&mut frame, &a.values);
        }
    }
    frame.count(doc.withheld.len());
    for w in &doc.withheld {
        frame.text(&w.external_key).text(&w.reason).i32(w.tenants);
    }
    frame.finish()
}

/// Per alias and property: the alias itself, its tenant, or the first
/// ancestor holding a value (an explicit empty one too).
fn origins(doc: &Document) -> Origins {
    let by_key: HashMap<&str, &Tenant> = doc
        .tenants
        .iter()
        .map(|t| (t.external_key.as_str(), t))
        .collect();
    let mut out = Origins::new();
    for tenant in &doc.tenants {
        for alias in &tenant.aliases {
            let mut origins = BTreeMap::new();
            for property in &doc.properties {
                let key = property.key.as_str();
                let origin = if alias.values.contains_key(key) {
                    Some(Origin::new("alias", &alias.alias_key))
                } else {
                    holder(tenant, key, &by_key).map(|(level, holder)| Origin::new(level, holder))
                };
                if let Some(origin) = origin {
                    origins.insert(key.to_owned(), origin);
                }
            }
            out.insert(alias.alias_key.clone(), Arc::new(origins));
        }
    }
    out
}

/// `("tenant", key)` when the tenant holds the value, `("ancestor", key)`
/// for the first ancestor that does.
fn holder<'a>(
    tenant: &'a Tenant,
    key: &str,
    by_key: &HashMap<&str, &'a Tenant>,
) -> Option<(&'static str, &'a str)> {
    let mut current = Some(tenant);
    let mut level = "tenant";
    for _ in 0..=by_key.len() {
        let here = current?;
        if here.values.contains_key(key) {
            return Some((level, &here.external_key));
        }
        level = "ancestor";
        current = here
            .parent_key
            .as_deref()
            .and_then(|p| by_key.get(p).copied());
    }
    None
}

/// Per tenant, the tenants above it from the root down. A parent the tree
/// does not deliver ends the path; a cycle stops after every tenant once.
fn ancestors(doc: &Document) -> HashMap<String, Arc<[Ancestor]>> {
    let by_key: HashMap<&str, &Tenant> = doc
        .tenants
        .iter()
        .map(|t| (t.external_key.as_str(), t))
        .collect();
    let above = |tenant: &Tenant| -> Arc<[Ancestor]> {
        let mut path = Vec::new();
        let mut parent = tenant.parent_key.as_deref();
        while let Some(here) = parent.and_then(|p| by_key.get(p)) {
            if path.len() == by_key.len() {
                break;
            }
            path.push(Ancestor {
                tenant: here.external_key.clone(),
                reference: here.reference_key.clone(),
                legacy_id: here.legacy_tenant_id,
                name: here.name.clone().unwrap_or_default(),
            });
            parent = here.parent_key.as_deref();
        }
        path.reverse();
        path.into()
    };
    (doc.tenants.iter())
        .map(|t| (t.external_key.clone(), above(t)))
        .collect()
}
