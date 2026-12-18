//! Verifies a complete rule wire v2 snapshot, in the contract's order: rule
//! bodies, lists, heads, bounds, decision identities, snapshot and generation
//! digests, manifest. Only a snapshot that passes every check is returned.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::contract::RulesContract;
use crate::manifest::{self, at, digest, int};
use crate::wire::{self, Bound};

/// One approved rule set of a verified snapshot.
pub(crate) struct VerifiedHead {
    pub id: i64,
    pub name: Option<String>,
    pub tenant: i64,
    /// The template it implements (`interface`).
    pub interface: Option<String>,
    pub version: i32,
    /// The verified `decidesHash`: rules in order, their lists, the bounds.
    pub decides: String,
    /// Canonical rule bodies in evaluation order.
    pub rules: Vec<String>,
    /// The lists those rules reference, by id.
    pub lists: BTreeMap<i64, Vec<String>>,
    pub bounds: BTreeMap<String, Bound>,
}

pub(crate) struct Verified {
    pub generation: String,
    pub heads: Vec<VerifiedHead>,
}

pub(crate) fn check(ok: bool, code: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(code.to_owned()) }
}

fn text(value: &Value, key: &str) -> Option<String> {
    at(value, key).and_then(Value::as_str).map(str::to_owned)
}

fn array(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Rule bodies by digest; each must hash to its digest, exactly once.
fn rules(document: &Value) -> Result<BTreeMap<String, String>, String> {
    let mut rules = BTreeMap::new();
    for rule in array(at(document, "rules")) {
        let hash = digest(at(rule, "content_hash"), "rule")?;
        let content = at(rule, "content").and_then(Value::as_str);
        check(
            content.is_some_and(|c| wire::sha256(c) == hash),
            "rule_hash_mismatch",
        )?;
        let fresh = rules.insert(hash.to_owned(), content.unwrap_or_default().to_owned());
        check(fresh.is_none(), "duplicate_rule")?;
    }
    Ok(rules)
}

/// Lists by id with their members and verified digest.
fn lists(
    document: &Value,
    contract: &RulesContract,
) -> Result<HashMap<i64, (Vec<String>, String)>, String> {
    let mut lists = HashMap::new();
    for list in array(at(document, "lists")) {
        check(
            at(list, "known") == Some(&Value::Bool(true)),
            "unknown_list",
        )?;
        check(
            int(at(list, "hashVersion")) == Some(1),
            "unsupported_list_object_hash_version",
        )?;
        let values: Option<Vec<String>> = at(list, "values")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect());
        let values = values.ok_or("invalid_list_values")?;
        let computed = wire::list(contract, &values);
        check(
            digest(at(list, "hash"), "list")? == computed,
            "list_hash_mismatch",
        )?;
        let id = int(at(list, "listId")).unwrap_or(0);
        check(
            lists.insert(id, (values, computed)).is_none(),
            "duplicate_list",
        )?;
    }
    Ok(lists)
}

fn bounds(value: Option<&Value>) -> Result<BTreeMap<String, Bound>, String> {
    let nodes = value
        .and_then(Value::as_array)
        .ok_or("missing_score_bounds")?;
    let mut bounds = BTreeMap::new();
    for node in nodes {
        let name = at(node, "techName").and_then(Value::as_str);
        let name = name.filter(|n| !n.is_empty()).ok_or("invalid_bound_name")?;
        let (min, max) = (at(node, "min"), at(node, "max"));
        check(min.is_some(), "missing_bound_min")?;
        check(max.is_some(), "missing_bound_max")?;
        let side = |v: Option<&Value>, code: &str| match v {
            Some(Value::Null) => Ok(None),
            v => int(v).map(Some).ok_or_else(|| code.to_owned()),
        };
        let min = side(min, "invalid_bound_min")?;
        let max = side(max, "invalid_bound_max")?;
        check(min.is_some() || max.is_some(), "empty_bound")?;
        check(
            !matches!((min, max), (Some(a), Some(b)) if a > b),
            "invalid_bound_range",
        )?;
        check(
            bounds.insert(name.to_owned(), (min, max)).is_none(),
            "duplicate_bound",
        )?;
    }
    Ok(bounds)
}

/// Every `listId` integer anywhere in a canonical rule body, first seen first.
fn list_ids(value: &Value, found: &mut BTreeSet<i64>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if let (true, Some(id)) = (key == "listId", int(Some(child))) {
                    found.insert(id);
                }
                list_ids(child, found);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| list_ids(v, found)),
        _ => {}
    }
}

/// Heads by rule set id, each once.
fn heads(document: &Value) -> Result<Vec<(i64, &Value)>, String> {
    let mut heads: Vec<(i64, &Value)> = Vec::new();
    for head in array(at(document, "heads")) {
        let id = int(at(head, "rule_set")).unwrap_or(0);
        check(heads.iter().all(|(h, _)| *h != id), "duplicate_head")?;
        heads.push((id, head));
    }
    Ok(heads)
}

/// What every head is checked against.
struct Parts<'a> {
    contract: &'a RulesContract,
    document: &'a Value,
    rules: BTreeMap<String, String>,
    lists: HashMap<i64, (Vec<String>, String)>,
    bounds: &'a Value,
}

impl<'a> Parts<'a> {
    /// A head's rule digests in evaluation order and the lists they name.
    fn order(&self, key: &str) -> Result<(Vec<&'a str>, BTreeSet<i64>), String> {
        let entries = at(self.document, "ruleSets")
            .and_then(|r| at(r, key))
            .and_then(Value::as_array)
            .ok_or("missing_rule_set")?;
        let mut ordered = Vec::new();
        let mut referenced = BTreeSet::new();
        for entry in entries {
            let hash = digest(at(entry, "content_hash"), "rule")?;
            let content = self.rules.get(hash).ok_or("missing_rule")?;
            ordered.push(hash);
            let body: Value = serde_json::from_str(content).map_err(|_| "invalid_rule")?;
            list_ids(&body, &mut referenced);
        }
        Ok((ordered, referenced))
    }

    /// One head with its bounds, rules, lists and decision identity checked.
    fn head(&self, id: i64, head: &'a Value) -> Result<(wire::Head<'a>, VerifiedHead), String> {
        let key = id.to_string();
        let bound_values = bounds(at(self.bounds, &key))?;
        let announced = digest(at(head, "boundsHash"), "bounds")?;
        check(
            announced == wire::bounds(self.contract, &bound_values),
            "bounds_hash_mismatch",
        )?;
        let (ordered, referenced) = self.order(&key)?;
        let mut list_hashes = BTreeMap::new();
        let mut members = BTreeMap::new();
        for list in referenced {
            let (values, hash) = self.lists.get(&list).ok_or("missing_list")?;
            list_hashes.insert(list, hash.clone());
            members.insert(list, values.clone());
        }
        let decides = digest(at(head, "decidesHash"), "decides")?;
        check(
            decides == wire::decides(self.contract, &ordered, &list_hashes, announced),
            "decides_hash_mismatch",
        )?;
        let tenant = int(at(head, "tenant")).unwrap_or(0);
        let version = int(at(head, "version")).and_then(|v| i32::try_from(v).ok());
        let framed = wire::Head {
            rule_set: id,
            tenant,
            version: version.unwrap_or(0),
            decides,
        };
        let verified = VerifiedHead {
            id,
            name: text(head, "name"),
            tenant,
            interface: text(head, "interface"),
            version: version.unwrap_or(0),
            decides: decides.to_owned(),
            rules: ordered.iter().map(|h| self.rules[*h].clone()).collect(),
            lists: members,
            bounds: bound_values,
        };
        Ok((framed, verified))
    }
}

/// Snapshot and generation digests, the manifest and its counts.
fn identity<'a>(
    parts: &Parts<'a>,
    framed: &mut [wire::Head<'_>],
    heads: usize,
    bound_sets: usize,
) -> Result<&'a str, String> {
    let document = parts.document;
    let snapshot = digest(at(document, "snapshotDigest"), "snapshot")?;
    check(
        snapshot == wire::snapshot(parts.contract, framed, &parts.rules),
        "snapshot_hash_mismatch",
    )?;
    let generation = digest(at(document, "generationDigest"), "generation")?;
    let manifest = at(document, "manifest").unwrap_or(&Value::Null);
    manifest::verify(manifest, parts.contract)?;
    check(
        at(manifest, "snapshotDigest").and_then(Value::as_str) == Some(snapshot)
            && at(manifest, "generationDigest").and_then(Value::as_str) == Some(generation),
        "generation_hash_mismatch",
    )?;
    let count = |key, n: usize| int(at(manifest, key)) == i64::try_from(n).ok();
    check(
        count("ruleSetCount", heads)
            && count("distinctRules", parts.rules.len())
            && count("distinctLists", parts.lists.len())
            && count("scoreBoundSets", bound_sets),
        "manifest_count_mismatch",
    )?;
    Ok(generation)
}

/// The verified generation of `document`, or the contract's error code.
pub(crate) fn verify(document: &Value, contract: &RulesContract) -> Result<Verified, String> {
    manifest::versions(document)?;
    let parts = Parts {
        contract,
        document,
        rules: rules(document)?,
        lists: lists(document, contract)?,
        bounds: at(document, "scoreBounds").unwrap_or(&Value::Null),
    };
    let heads = heads(document)?;
    let bound_ids: BTreeSet<i64> = parts.bounds.as_object().map_or_else(BTreeSet::new, |m| {
        m.keys().filter_map(|k| k.parse().ok()).collect()
    });
    let head_ids: BTreeSet<i64> = heads.iter().map(|(id, _)| *id).collect();
    check(bound_ids == head_ids, "score_bounds_scope_mismatch")?;
    let mut framed = Vec::new();
    let mut verified = Vec::new();
    for (id, head) in &heads {
        let (frame, head) = parts.head(*id, head)?;
        framed.push(frame);
        verified.push(head);
    }
    let used: BTreeSet<i64> = verified
        .iter()
        .flat_map(|h| h.lists.keys().copied())
        .collect();
    check(
        used == parts.lists.keys().copied().collect(),
        "unexpected_list",
    )?;
    let generation = identity(&parts, &mut framed, heads.len(), bound_ids.len())?;
    Ok(Verified {
        generation: generation.to_owned(),
        heads: verified,
    })
}
