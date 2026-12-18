//! In-process store for tests and local runs. Not durable.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use decyra_sdk::async_trait;
use serde_json::Value;

use decyra_sdk::{
    Condition, KeyResult, Record, Stamp, StateError, StateStore, Step, StoreCapabilities,
    WriteOutcome, holds,
};

#[derive(Debug, Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, Entry>>,
}

#[derive(Debug)]
struct Entry {
    record: Record,
    expires_at: Option<i64>,
}

fn canonical(key: &Value) -> String {
    key.to_string()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl MemoryStore {
    fn items(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The record, unless it has expired (an expired item counts as missing).
fn live<'a>(items: &'a HashMap<String, Entry>, id: &str) -> Option<&'a Record> {
    items
        .get(id)
        .filter(|e| e.expires_at.is_none_or(|at| at > now()))
        .map(|e| &e.record)
}

#[async_trait]
impl StateStore for MemoryStore {
    fn capabilities(&self) -> StoreCapabilities {
        StoreCapabilities {
            partial_update: true,
            versioned: true,
            expiring: true,
        }
    }

    async fn get(&self, key: &Value, _deadline: Instant) -> Result<Option<Record>, StateError> {
        Ok(live(&self.items(), &canonical(key)).cloned())
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        _deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        let items = self.items();
        Ok(keys
            .iter()
            .map(|key| match live(&items, &canonical(key)) {
                Some(record) => KeyResult::Found(record.clone()),
                None => KeyResult::Missing,
            })
            .collect())
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        _deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let mut items = self.items();
        let id = canonical(key);
        if !holds(condition, live(&items, &id)) {
            return Ok(WriteOutcome::ConditionFailed);
        }
        // Also unconditional: a merge writer that read the old version
        // must fail its condition.
        let version = live(&items, &id).map_or(0, |r| r.version) + 1;
        let record = Record {
            value: value.clone(),
            version,
        };
        let expires_at = stamp.expires_at;
        items.insert(id, Entry { record, expires_at });
        Ok(WriteOutcome::Applied)
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        _deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        Ok(match self.apply(key, steps, condition)? {
            Some(_) => WriteOutcome::Applied,
            None => WriteOutcome::ConditionFailed,
        })
    }

    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        _deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        self.apply(key, steps, condition)
    }

    fn takes(&self) -> bool {
        true
    }

    async fn take(&self, key: &Value, _deadline: Instant) -> Result<Option<Record>, StateError> {
        let mut items = self.items();
        let id = canonical(key);
        let found = live(&items, &id).is_some();
        Ok(found.then(|| items.remove(&id)).flatten().map(|e| e.record))
    }

    /// Free, expired or already `owner`'s: the lease is `owner`'s until
    /// `expires_at`.
    async fn lease(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        _deadline: Instant,
    ) -> Result<bool, StateError> {
        let mut items = self.items();
        let id = canonical(key);
        let current = live(&items, &id);
        if current.is_some_and(|r| !owned(&r.value, owner)) {
            return Ok(false);
        }
        let record = Record {
            value: decyra_sdk::lease_value(owner),
            version: current.map_or(0, |r| r.version) + 1,
        };
        let expires_at = Some(expires_at);
        items.insert(id, Entry { record, expires_at });
        Ok(true)
    }

    async fn release(
        &self,
        key: &Value,
        owner: &str,
        _deadline: Instant,
    ) -> Result<bool, StateError> {
        let mut items = self.items();
        let id = canonical(key);
        let held = live(&items, &id).is_some_and(|r| owned(&r.value, owner));
        Ok(held && items.remove(&id).is_some())
    }
}

fn owned(value: &Value, owner: &str) -> bool {
    value.get("owner").and_then(Value::as_str) == Some(owner)
}

impl MemoryStore {
    /// `steps` under one lock; the new value, or `None` when the condition failed.
    fn apply(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
    ) -> Result<Option<Value>, StateError> {
        let mut items = self.items();
        let id = canonical(key);
        let current = live(&items, &id);
        if !holds(condition, current) {
            return Ok(None);
        }
        let mut value = current.map_or(Value::Null, |r| r.value.clone());
        let version = current.map_or(0, |r| r.version) + 1;
        // A partial update keeps the item's expiry.
        let expires_at = current.and(items.get(&id)).and_then(|e| e.expires_at);
        decyra_sdk::apply_steps(&mut value, steps).map_err(StateError::Invalid)?;
        let record = Record {
            value: value.clone(),
            version,
        };
        items.insert(id, Entry { record, expires_at });
        Ok(Some(value))
    }
}
