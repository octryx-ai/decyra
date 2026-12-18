//! What `list_match` makes of its hits: the entries as the result shows
//! them, and the hit counts.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::index::{ListEntry, ListIndex};

/// Counts the hits of one check, with each key as reports may show it.
pub(crate) fn count(index: &ListIndex, list: &str, tenant: Option<&str>, hits: &[&ListEntry]) {
    let shown = |id: &str| {
        let entry = hits.iter().find(|e| e.id == id);
        entry.map_or_else(String::new, |e| index.shown(e))
    };
    let ids = hits.iter().map(|e| e.id.as_str());
    let version = hits.first().and_then(|e| e.list_version.as_deref());
    let tenant = tenant.unwrap_or_default();
    decyra_sdk::hits::list_hits().record(list, version, tenant, ids, &shown);
}

/// An entry as a hit shows it; `keys` (every key field) only for an entry
/// with several, `source` and `reason` only when it has them.
pub(crate) fn entry(e: &ListEntry) -> Value {
    let mut entry = json!({
        "list": e.list, "id": e.id, "keyType": e.key_type, "key": e.key,
        "tenant": e.tenant, "riskLevel": e.risk_level, "tags": e.tags,
        "listVersion": e.list_version,
    });
    if !e.also.is_empty() {
        let keys: Map<String, Value> = (e.fields())
            .map(|(t, k)| (t.to_owned(), json!(k)))
            .collect();
        entry["keys"] = Value::Object(keys);
    }
    for (name, value) in [("source", &e.source), ("reason", &e.reason)] {
        if let Some(value) = value {
            entry[name] = json!(value);
        }
    }
    entry
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
