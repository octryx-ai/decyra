//! Which rule set each tenant runs per template (`effective`, beside the
//! rule wire v2): entries `{tenant, template, ruleSet, inheritedFrom}` with
//! their own digest `effectiveDigest`, also in the manifest with
//! `effectiveCount`. Read only when the bundle declares the digest's prefix;
//! then the digest is recomputed, the manifest must agree and every entry
//! must name a verified head of its template. Tenants are the producer's
//! tenant keys; templates compare without case, as the producer does.
//!
//! Not signed: the producer's signature covers neither `effectiveDigest`
//! nor `heads[].interface`, and neither is framed into the snapshot or
//! generation digest.

use std::collections::HashMap;

use serde_json::Value;

use crate::contract::{RulesContract, prefix};
use crate::frame::Frame;
use crate::manifest::{at, digest, int};
use crate::snapshot::{VerifiedHead, check};

/// One tenant's rule set for one template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub template: String,
    pub rule_set: i64,
    /// The tenant whose rule set it is, when inherited.
    pub inherited_from: Option<String>,
}

/// A verified mapping, by tenant and template in lower case.
pub(crate) struct Mapping {
    pub digest: String,
    entries: HashMap<(String, String), Entry>,
}

impl Mapping {
    pub fn get(&self, tenant: &str, template: &str) -> Option<&Entry> {
        let key = (tenant.to_owned(), template.to_lowercase());
        self.entries.get(&key)
    }
}

fn entry(value: &Value) -> Result<(String, Entry), String> {
    let text = |key| {
        let text = at(value, key).and_then(Value::as_str);
        text.filter(|t| !t.is_empty()).map(str::to_owned)
    };
    let invalid = || "invalid_effective_entry".to_owned();
    let inherited_from = match at(value, "inheritedFrom") {
        None | Some(Value::Null) => None,
        Some(_) => Some(text("inheritedFrom").ok_or_else(invalid)?),
    };
    let entry = Entry {
        template: text("template").ok_or_else(invalid)?,
        rule_set: int(at(value, "ruleSet")).ok_or_else(invalid)?,
        inherited_from,
    };
    Ok((text("tenant").ok_or_else(invalid)?, entry))
}

/// The digest over the entries, ordered by tenant, then template (bytes).
fn framed(prefix_text: &str, entries: &[(String, Entry)]) -> String {
    let mut ordered: Vec<&(String, Entry)> = entries.iter().collect();
    ordered.sort_by(|(a, x), (b, y)| {
        (a.as_bytes(), x.template.as_bytes()).cmp(&(b.as_bytes(), y.template.as_bytes()))
    });
    let mut frame = Frame::new(&prefix(prefix_text));
    frame.count(ordered.len());
    for (tenant, e) in ordered {
        frame.text(tenant).text(&e.template).i64(e.rule_set);
        frame.optional_text(e.inherited_from.as_deref());
    }
    frame.finish()
}

/// The verified mapping of `document`; `None` when the bundle does not
/// declare its prefix.
pub(crate) fn verify(
    document: &Value,
    contract: &RulesContract,
    heads: &[VerifiedHead],
) -> Result<Option<Mapping>, String> {
    let Some(prefix_text) = &contract.effective_hash_prefix else {
        return Ok(None);
    };
    let values = at(document, "effective").and_then(Value::as_array);
    let values = values.ok_or("missing_effective")?;
    let entries = values.iter().map(entry).collect::<Result<Vec<_>, _>>()?;
    let digest = announced(document, prefix_text, &entries)?;
    let interfaces: HashMap<i64, Option<String>> = heads
        .iter()
        .map(|h| (h.id, h.interface.as_ref().map(|i| i.to_lowercase())))
        .collect();
    let mut by_key = HashMap::new();
    for (tenant, e) in entries {
        let interface = interfaces
            .get(&e.rule_set)
            .ok_or("unknown_effective_rule_set")?;
        let template = e.template.to_lowercase();
        check(
            interface.as_ref() == Some(&template),
            "effective_template_mismatch",
        )?;
        let fresh = by_key.insert((tenant, template), e).is_none();
        check(fresh, "duplicate_effective_entry")?;
    }
    Ok(Some(Mapping {
        digest,
        entries: by_key,
    }))
}

/// The digest the document and its manifest announce, recomputed.
fn announced(
    document: &Value,
    prefix_text: &str,
    entries: &[(String, Entry)],
) -> Result<String, String> {
    let announced = digest(at(document, "effectiveDigest"), "effective")?;
    check(
        announced == framed(prefix_text, entries),
        "effective_hash_mismatch",
    )?;
    let manifest = at(document, "manifest").unwrap_or(&Value::Null);
    let in_manifest = at(manifest, "effectiveDigest").and_then(Value::as_str);
    check(in_manifest == Some(announced), "effective_hash_mismatch")?;
    let count = int(at(manifest, "effectiveCount"));
    check(
        count == i64::try_from(entries.len()).ok(),
        "manifest_count_mismatch",
    )?;
    Ok(announced.to_owned())
}
