//! The binary frames and SHA-256 digests of the rule wire v2
//! (RUNTIME-RULE-CONTRACT-V2): counts and text lengths as 4-byte big-endian,
//! ids as signed big-endian, inner digests as their 32 raw bytes. The frame
//! prefixes and the producer's source id come from the bundle
//! (`contract.rules`); the engine's id and release from the engine itself.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::contract::{RulesContract, prefix};
use crate::frame::{Frame, encode};

/// The evaluator a generation is released for: the engine the `rules` node
/// links, as it names itself (pinned in the manifest, framed into the
/// generation digest).
pub(crate) const ENGINE_ID: &str = canonical_rule_engine::ENGINE_ID;

/// The core releases a generation may name: those whose decisions are the
/// linked engine's. 0.2.0 only added typed inputs (`transaction_values`,
/// `variables`); its conformance vectors are 0.1.0's, unchanged, and the
/// contract version stayed 1. the producer names the release it built a generation
/// for (0.1.0 today); one not listed here is refused, so a release that
/// decides differently needs a deliberate entry.
pub(crate) const CORE_RELEASES: [&str; 2] = [
    "canonical-rule-engine/0.1.0",
    canonical_rule_engine::CORE_RELEASE_ID,
];

/// A score bound: `min`/`max`, `None` for open.
pub(crate) type Bound = (Option<i64>, Option<i64>);

/// One head as the snapshot digest frames it.
pub(crate) struct Head<'a> {
    pub rule_set: i64,
    pub tenant: i64,
    pub version: i32,
    pub decides: &'a str,
}

/// SHA-256 of `text` as lowercase hex.
pub(crate) fn sha256(text: &str) -> String {
    encode(&Sha256::digest(text.as_bytes()))
}

/// 64 lowercase hex characters.
pub(crate) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn list(c: &RulesContract, values: &[String]) -> String {
    let mut ordered: Vec<&str> = values.iter().map(String::as_str).collect();
    ordered.sort_unstable();
    ordered.dedup();
    let mut frame = Frame::new(&prefix(&c.list_hash_prefix));
    frame.count(ordered.len());
    for value in ordered {
        frame.text(value);
    }
    frame.finish()
}

/// `bounds` by variable name (a `BTreeMap` orders by UTF-8 bytes).
pub(crate) fn bounds(c: &RulesContract, bounds: &BTreeMap<String, Bound>) -> String {
    let mut frame = Frame::new(&prefix(&c.score_bounds_hash_prefix));
    frame.count(bounds.len());
    for (name, (min, max)) in bounds {
        frame.text(name);
        for side in [min, max] {
            frame.optional_i64(*side);
        }
    }
    frame.finish()
}

/// Rules in evaluation order, referenced lists by id, the bounds digest.
pub(crate) fn decides(
    c: &RulesContract,
    rules: &[&str],
    lists: &BTreeMap<i64, String>,
    bounds: &str,
) -> String {
    let mut frame = Frame::new(&prefix(&c.decides_hash_prefix));
    frame.count(rules.len());
    for rule in rules {
        frame.digest(rule);
    }
    frame.count(lists.len());
    for (id, digest) in lists {
        frame.i64(*id).digest(digest);
    }
    frame.digest(bounds).finish()
}

pub(crate) fn tenant_scope(c: &RulesContract, tenants: &[i64]) -> String {
    let mut ordered = tenants.to_vec();
    ordered.sort_unstable();
    ordered.dedup();
    let mut frame = Frame::new(&prefix(&c.tenant_scope_hash_prefix));
    frame.count(ordered.len());
    for tenant in ordered {
        frame.i64(tenant);
    }
    frame.finish()
}

/// `rules`: canonical content by its digest (ordered by the digest's bytes).
pub(crate) fn snapshot(
    c: &RulesContract,
    heads: &mut [Head<'_>],
    rules: &BTreeMap<String, String>,
) -> String {
    heads.sort_by_key(|h| h.rule_set);
    let mut frame = Frame::new(&prefix(&c.snapshot_hash_prefix));
    frame.count(heads.len());
    for head in heads.iter() {
        frame
            .i64(head.rule_set)
            .i64(head.tenant)
            .i32(head.version)
            .digest(head.decides);
    }
    frame.count(rules.len());
    for (digest, content) in rules {
        frame.digest(digest).text(content);
    }
    frame.finish()
}

/// The generation digest; `core_release` as the manifest names it (one of
/// `CORE_RELEASES`).
pub(crate) fn generation(
    c: &RulesContract,
    snapshot: &str,
    scope: &str,
    core_release: &str,
) -> String {
    let mut frame = Frame::new(&prefix(&c.generation_hash_prefix));
    frame
        .text(&c.source_id)
        .text(ENGINE_ID)
        .i32(1)
        .i32(1)
        .text(core_release);
    // wire schema, list, bounds, decides, snapshot, generation, manifest
    for version in [2, 1, 1, 2, 1, 1, 1] {
        frame.i32(version);
    }
    frame.digest(scope).digest(snapshot).finish()
}
