//! Held contributions on any versioned, expiring state store that can take,
//! built from its operations only. Items (the datasource's key prefix
//! applies):
//! - per profile the overlay key (chosen by the bundle):
//!   `{<field of id>: change}`, expiring `ttl` after the last add to it;
//! - `pending:entry:<id>`: `{changes, keys, dueSet, due, data}`, expiring
//!   `ttl` after its add;
//! - per due set `SHARDS` index items `<dueSet>#<n>`: `{<field of id>: due}`,
//!   an id always in the same one (FNV-1a of the id).
//!
//! An add writes the profile items, then the entry (replacing an earlier
//! add of the same id in the same step), then the index, so an id in the
//! index always had its entry; an entry due later than `LATER` seconds is
//! written all at once, since no sweep reaches it before (and an advice
//! takes it only after the answer that follows the add). Taking the entry (`take`) decides
//! who gets it; removing its fields afterwards is idempotent (`take.rs`).

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use decyra_sdk::{
    Condition, KeyResult, Path, Stamp, StateError, StateStore, Step, async_trait, modify,
};
use futures_util::future::{join, join_all};
use serde_json::{Map, Value, json};

use super::{HeldChanges, HeldEntries, Hold, Pick, Taken, field, id_of};

/// Below the key prefix: entry `ENTRY<id>`.
pub const ENTRY: &str = "pending:entry:";
/// Index items per due set: adds spread over them, a sweep reads all in
/// one batch.
pub const SHARDS: u64 = 16;
/// An entry due more than this many seconds after its add is written in
/// one round trip (profile items, entry and index at once): no sweep can
/// take it in the meantime. One due sooner keeps the order below.
const LATER: f64 = 60.0;

pub struct StoreHeld {
    pub(super) store: Arc<dyn StateStore>,
}

impl StoreHeld {
    #[must_use]
    pub fn new(store: Arc<dyn StateStore>) -> Self {
        Self { store }
    }
}

pub(super) fn entry_key(id: &str) -> Value {
    Value::String(format!("{ENTRY}{id}"))
}

pub(super) fn shard_key(set: &str, id: &str) -> Value {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    Value::String(format!("{set}#{}", hash % SHARDS))
}

pub(super) fn shard_keys(set: &str) -> Vec<Value> {
    (0..SHARDS)
        .map(|n| Value::String(format!("{set}#{n}")))
        .collect()
}

/// The path of a field written by `field`.
pub(super) fn path(field: &str) -> Result<Path, StateError> {
    Path::parse(field).map_err(StateError::Invalid)
}

/// Removes `fields` from the item at `key` in one update, keeping its
/// expiry; an item that is gone stays gone.
pub(super) async fn remove(
    store: &dyn StateStore,
    key: &Value,
    fields: &[&str],
    deadline: Instant,
) -> Result<(), StateError> {
    let steps = (fields.iter())
        .map(|field| Ok(Step::Remove(path(field)?)))
        .collect::<Result<Vec<_>, StateError>>()?;
    store
        .update(key, &steps, Some(Condition::Exists), deadline)
        .await?;
    Ok(())
}

fn epoch_seconds() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl StoreHeld {
    /// Puts `change` under `field` in the profile item at `key` and renews
    /// its expiry.
    async fn put_change(
        &self,
        key: &Value,
        field: &str,
        change: &Value,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<(), StateError> {
        let stamp = Stamp {
            updated_at: None,
            expires_at: Some(expires_at),
        };
        let merge = |current: Option<&Value>| {
            let mut map = current
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            map.insert(field.to_owned(), change.clone());
            Ok(Value::Object(map))
        };
        modify(self.store.as_ref(), key, stamp, deadline, merge).await?;
        Ok(())
    }

    /// An entry added again leaves the profile items and the due set of
    /// its earlier add that it no longer uses.
    async fn leave(
        &self,
        old: &Value,
        entry: &Hold<'_>,
        field: &str,
        deadline: Instant,
    ) -> Result<(), StateError> {
        let store = self.store.as_ref();
        let kept = |key: &&Value| entry.parts.iter().any(|(k, _)| k == *key);
        let mut stale: Vec<Value> = (old["keys"].as_array().into_iter().flatten())
            .filter(|key| !kept(key))
            .cloned()
            .collect();
        if let Some(set) = old["dueSet"].as_str().filter(|s| *s != entry.due_set) {
            stale.push(shard_key(set, entry.id));
        }
        let removed = join_all(
            stale
                .iter()
                .map(|key| async move { remove(store, key, &[field], deadline).await }),
        );
        removed.await.into_iter().collect()
    }
}

#[async_trait]
impl HeldEntries for StoreHeld {
    async fn hold(&self, entry: &Hold<'_>, deadline: Instant) -> Result<(), StateError> {
        let (field, key) = (field(entry.id), entry_key(entry.id));
        let expires_at = epoch_seconds().saturating_add_unsigned(entry.ttl.get());
        let parts = (entry.parts.iter()).map(|(profile, change)| {
            self.put_change(profile, &field, change, expires_at, deadline)
        });
        let stamp = Stamp {
            updated_at: None,
            expires_at: Some(expires_at),
        };
        let value = entry_value(entry);
        let replaced = self.store.put_replacing(&key, &value, stamp, deadline);
        let steps = [Step::Set(path(&field)?, json!(entry.due))];
        let shard = shard_key(entry.due_set, entry.id);
        let index = self.store.update(&shard, &steps, None, deadline);
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let old = if entry.due > now + LATER {
            // Nothing takes it before it is due: all writes at once.
            let (written, (old, indexed)) = join(join_all(parts), join(replaced, index)).await;
            written.into_iter().collect::<Result<(), _>>()?;
            indexed?;
            old?
        } else {
            for written in join_all(parts).await {
                written?;
            }
            let old = replaced.await?;
            index.await?;
            old
        };
        if let Some(old) = old {
            self.leave(&old.value, entry, &field, deadline).await?;
        }
        Ok(())
    }

    async fn take(&self, pick: &Pick<'_>, deadline: Instant) -> Result<Vec<Taken>, StateError> {
        super::take::take(self.store.as_ref(), pick, deadline).await
    }

    async fn read(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<HeldChanges>, StateError> {
        let read = self.store.batch_get(keys, deadline).await?;
        (read.into_iter())
            .map(|result| match result {
                KeyResult::Found(record) => Ok(changes(record.value)),
                KeyResult::Missing => Ok(Vec::new()),
                KeyResult::Unresolved(why) => Err(StateError::Backend(why)),
            })
            .collect()
    }
}

/// The held changes of a profile item by pending id.
fn changes(value: Value) -> HeldChanges {
    let Value::Object(map) = value else {
        return Vec::new();
    };
    (map.into_iter())
        .filter_map(|(field, change)| Some((id_of(&field)?, change)))
        .collect()
}

/// The stored entry: `{changes, keys, dueSet, due, data}`.
fn entry_value(entry: &Hold<'_>) -> Value {
    let keys: Vec<Value> = entry.parts.iter().map(|(k, _)| k.clone()).collect();
    let mut value = Map::new();
    value.insert("changes".into(), entry.changes.clone());
    value.insert("keys".into(), Value::Array(keys));
    value.insert("dueSet".into(), json!(entry.due_set));
    value.insert("due".into(), json!(entry.due));
    if let Some(data) = entry.data {
        value.insert("data".into(), data.clone());
    }
    Value::Object(value)
}
