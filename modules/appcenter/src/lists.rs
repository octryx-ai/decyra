//! The lists snapshot (signed pull v1): every active entry, flat. Used only
//! when every entry hash, every list version and the generation digest
//! recompute and the signature covers them all. Domain and hash prefixes
//! come from the bundle (`contract.lists`).

use std::collections::{BTreeMap, HashSet};

use decyra_module_lists::{ListEntry, ListIndex};
use serde::Deserialize;
use serde_json::Value;

use crate::contract::{ListsContract, prefix};
use crate::frame::Frame;
use crate::list_filter;
use crate::manifest::at;
use crate::signature;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    schema_version: i64,
    content_kind: String,
    generation_digest: String,
    entries: Vec<Entry>,
    manifest: Value,
}

#[derive(Deserialize)]
struct Entry {
    list_name: String,
    /// Empty: every tenant.
    tenant_id: String,
    key_type: String,
    key: String,
    risk_level: Option<String>,
    tags: Vec<String>,
    valid_from: Option<String>,
    valid_to: Option<String>,
    #[serde(rename = "entry_id")]
    id: String,
    list_version: String,
}

fn check(ok: bool, code: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(code.to_owned()) }
}

/// Parses and verifies a snapshot document; any failure is refused.
/// `filter` is the lists asked for (unique, sorted); `None`: every list.
pub(crate) fn verify(
    document: &[u8],
    pinned: &BTreeMap<String, String>,
    contract: &ListsContract,
    filter: Option<&[String]>,
) -> Result<ListIndex, String> {
    let doc: Document = serde_json::from_slice(document).map_err(|e| format!("lists: {e}"))?;
    check(doc.schema_version == 1, "unsupported_schema_version")?;
    check(doc.content_kind == "lists", "unsupported_content_kind")?;
    let announced = at(&doc.manifest, "generationDigest").and_then(Value::as_str);
    check(
        announced == Some(&doc.generation_digest),
        "manifest_generation_digest_mismatch",
    )?;
    let entry = prefix(&contract.entry_hash_prefix);
    let hashes: Vec<String> = doc.entries.iter().map(|e| entry_hash(&entry, e)).collect();
    check(
        generation(&doc, contract, filter, hashes.clone())? == doc.generation_digest,
        "generation_digest_mismatch",
    )?;
    check_versions(
        &doc.entries,
        &hashes,
        &prefix(&contract.version_hash_prefix),
    )?;
    let signed = at(&doc.manifest, "signature");
    let domain = &contract.signature_domain;
    signature::verify_lines(signed, domain, &doc.generation_digest, hashes, pinned)?;
    Ok(ListIndex::new(doc.generation_digest, entries(doc.entries)?))
}

/// The generation digest the entries give: over every list, or bound to
/// the lists asked for, which the snapshot must hold and not exceed.
fn generation(
    doc: &Document,
    contract: &ListsContract,
    filter: Option<&[String]>,
    hashes: Vec<String>,
) -> Result<String, String> {
    let Some(names) = filter else {
        return Ok(digest_of(&prefix(&contract.generation_hash_prefix), hashes));
    };
    let filtered =
        (contract.filtered_generation_hash_prefix.as_ref()).ok_or("contract_not_declared")?;
    let lists = doc.entries.iter().map(|e| e.list_name.as_str());
    list_filter::covered(names, &doc.manifest, lists)?;
    Ok(list_filter::digest(&prefix(filtered), names, hashes))
}

/// Each entry names the version of its list: the digest of its entries.
fn check_versions(entries: &[Entry], hashes: &[String], version: &[u8]) -> Result<(), String> {
    let mut by_list: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (entry, hash) in entries.iter().zip(hashes) {
        by_list
            .entry(&entry.list_name)
            .or_default()
            .push(hash.clone());
    }
    let versions: BTreeMap<&str, String> = by_list
        .into_iter()
        .map(|(name, hashes)| (name, digest_of(version, hashes)[..16].to_owned()))
        .collect();
    for entry in entries {
        let version = versions.get(entry.list_name.as_str());
        check(
            version == Some(&entry.list_version),
            "list_version_mismatch",
        )?;
    }
    Ok(())
}

fn entries(wire: Vec<Entry>) -> Result<Vec<ListEntry>, String> {
    let mut ids = HashSet::new();
    let mut entries = Vec::with_capacity(wire.len());
    for e in wire {
        check(ids.insert(e.id.clone()), "duplicate_entry_id")?;
        entries.push(ListEntry {
            valid_from: e.valid_from.as_deref().map(epoch).transpose()?,
            valid_to: e.valid_to.as_deref().map(epoch).transpose()?,
            tenant: Some(e.tenant_id).filter(|t| !t.is_empty()),
            list: e.list_name,
            key_type: e.key_type,
            key: e.key,
            also: Vec::new(),
            risk_level: e.risk_level,
            tags: e.tags,
            list_version: Some(e.list_version),
            id: e.id,
            source: None,
            reason: None,
        });
    }
    Ok(entries)
}

fn entry_hash(prefix: &[u8], e: &Entry) -> String {
    let mut frame = Frame::new(prefix);
    frame
        .text(&e.list_name)
        .text(&e.tenant_id)
        .text(&e.key_type)
        .text(&e.key)
        .optional_text(e.risk_level.as_deref())
        .count(e.tags.len());
    for tag in &e.tags {
        frame.text(tag);
    }
    frame
        .optional_text(e.valid_from.as_deref())
        .optional_text(e.valid_to.as_deref())
        .text(&e.id)
        .finish()
}

fn digest_of(domain: &[u8], mut hashes: Vec<String>) -> String {
    hashes.sort_unstable();
    let mut frame = Frame::new(domain);
    frame.count(hashes.len());
    hashes.iter().fold(&mut frame, |f, h| f.digest(h)).finish()
}

/// `YYYY-MM-DDTHH:MM:SSZ` (UTC) as epoch seconds.
fn epoch(text: &str) -> Result<i64, String> {
    let invalid = || format!("invalid_timestamp: {text}");
    let bytes = text.as_bytes();
    let shape = bytes.len() == 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[19] == b'Z';
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let parts = [(0, 4), (5, 7), (8, 10), (11, 13), (14, 16), (17, 19)].map(|(f, t)| number(f, t));
    let [
        Some(year),
        Some(month),
        Some(day),
        Some(hour),
        Some(minute),
        Some(second),
    ] = parts
    else {
        return Err(invalid());
    };
    let time_ok = hour <= 23 && minute <= 59 && second <= 59;
    if !shape || !(1..=12).contains(&month) || !(1..=31).contains(&day) || !time_ok {
        return Err(invalid());
    }
    Ok(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Days since 1970-01-01 in the proleptic Gregorian calendar (H. Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    #[test]
    fn timestamps() {
        assert_eq!(super::epoch("1970-01-01T00:00:00Z"), Ok(0));
        assert_eq!(super::epoch("2026-01-01T00:00:00Z"), Ok(1_767_225_600));
        assert_eq!(super::epoch("2000-02-29T12:30:15Z"), Ok(951_827_415));
        assert!(super::epoch("2026-01-01 00:00:00").is_err());
    }
}
