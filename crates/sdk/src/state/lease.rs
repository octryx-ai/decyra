//! Leases over any versioned, expiring store: the owner is part of the
//! value, a takeover is guarded by the version. Stores with a native
//! conditional write override `lease` and `release` (one round trip).

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{Condition, Stamp, StateError, StateStore, WriteOutcome};

/// The value a lease item holds.
#[must_use]
pub fn lease_value(owner: &str) -> Value {
    json!({"owner": owner})
}

fn owned_by(value: &Value, owner: &str) -> bool {
    value.get("owner").and_then(Value::as_str) == Some(owner)
}

pub(super) async fn acquire<S: StateStore + ?Sized>(
    store: &S,
    key: &Value,
    owner: &str,
    expires_at: i64,
    deadline: Instant,
) -> Result<bool, StateError> {
    let condition = match store.get_consistent(key, deadline).await? {
        None => Condition::NotExists,
        Some(record) if owned_by(&record.value, owner) => Condition::VersionIs(record.version),
        Some(_) => return Ok(false),
    };
    let stamp = Stamp {
        updated_at: None,
        expires_at: Some(expires_at),
    };
    let value = lease_value(owner);
    let written = store.put(key, &value, Some(condition), stamp, deadline);
    Ok(written.await? == WriteOutcome::Applied)
}

/// Lets the item expire now: every store counts it as missing from then on.
pub(super) async fn release<S: StateStore + ?Sized>(
    store: &S,
    key: &Value,
    owner: &str,
    deadline: Instant,
) -> Result<bool, StateError> {
    let Some(record) = store.get_consistent(key, deadline).await? else {
        return Ok(false);
    };
    if !owned_by(&record.value, owner) {
        return Ok(false);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let stamp = Stamp {
        updated_at: None,
        expires_at: Some(now),
    };
    let condition = Some(Condition::VersionIs(record.version));
    let written = store.put(key, &Value::Null, condition, stamp, deadline);
    Ok(written.await? == WriteOutcome::Applied)
}
