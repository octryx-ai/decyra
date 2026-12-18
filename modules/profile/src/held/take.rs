//! Taking held entries on a state store: `take` of the entry item decides
//! (of concurrent takers exactly one gets it), then the taken ids leave the
//! profile items and the due index, one update per item for all of them.
//! That cleanup is idempotent; when it fails, the entries are still put
//! out (they are taken, their changes must be written) and their fields
//! expire with their items.

use std::collections::HashMap;
use std::time::Instant;

use decyra_sdk::{KeyResult, StateError, StateStore};
use futures_util::future::join_all;
use serde_json::Value;

use super::store::{entry_key, remove, shard_key, shard_keys};
use super::{Pick, Taken, field, id_of};

/// Fields to remove, per item.
#[derive(Default)]
struct Removals {
    at: HashMap<String, usize>,
    items: Vec<(Value, Vec<String>)>,
}

impl Removals {
    fn add(&mut self, key: Value, field: &str) {
        let next = self.items.len();
        let i = *self.at.entry(key.to_string()).or_insert(next);
        if i == next {
            self.items.push((key, Vec::new()));
        }
        self.items[i].1.push(field.to_owned());
    }

    async fn apply(self, store: &dyn StateStore, deadline: Instant) {
        let removed = (self.items.iter()).map(|(key, fields)| {
            let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
            async move { remove(store, key, &fields, deadline).await }
        });
        for error in join_all(removed).await.into_iter().filter_map(Result::err) {
            tracing::warn!(%error, "taken entries' fields not removed; they expire");
        }
    }
}

pub(super) async fn take(
    store: &dyn StateStore,
    pick: &Pick<'_>,
    deadline: Instant,
) -> Result<Vec<Taken>, StateError> {
    let (ids, set) = match pick {
        Pick::Ids(ids) => (ids.to_vec(), None),
        Pick::DueBy { set, at, limit } => {
            (due(store, set, *at, *limit, deadline).await?, Some(*set))
        }
    };
    let keys: Vec<Value> = ids.iter().map(|id| entry_key(id)).collect();
    let taken = join_all(keys.iter().map(|key| store.take(key, deadline))).await;
    let (mut out, mut removals, mut failed) = (Vec::new(), Removals::default(), None);
    for (id, taken) in ids.iter().zip(taken) {
        let field = field(id);
        match taken {
            Ok(Some(record)) => out.push(entry(id, record.value, &field, &mut removals)),
            // A sweep found the id, its entry is gone (taken or expired).
            Ok(None) => {
                if let Some(set) = set {
                    removals.add(shard_key(set, id), &field);
                }
            }
            Err(error) => failed = Some(error),
        }
    }
    removals.apply(store, deadline).await;
    match failed {
        // Entries taken before the failure must still be written.
        Some(error) if out.is_empty() => Err(error),
        Some(error) => {
            tracing::warn!(%error, "some held entries not taken; a later take gets them");
            Ok(out)
        }
        None => Ok(out),
    }
}

/// The taken entry `id`; its fields go to `removals`.
fn entry(id: &str, mut entry: Value, field: &str, removals: &mut Removals) -> Taken {
    if let Value::Array(keys) = entry["keys"].take() {
        for key in keys {
            removals.add(key, field);
        }
    }
    if let Some(set) = entry["dueSet"].as_str() {
        removals.add(shard_key(set, id), field);
    }
    let data = entry.get_mut("data").map(Value::take);
    Taken {
        id: id.to_owned(),
        changes: entry["changes"].take(),
        data,
    }
}

/// The ids of due set `set` due by `at`, earliest first, then by id.
async fn due(
    store: &dyn StateStore,
    set: &str,
    at: f64,
    limit: u32,
    deadline: Instant,
) -> Result<Vec<String>, StateError> {
    let mut due = Vec::new();
    for result in store.batch_get(&shard_keys(set), deadline).await? {
        let index = match result {
            KeyResult::Found(record) => record.value,
            KeyResult::Missing => continue,
            KeyResult::Unresolved(why) => return Err(StateError::Backend(why)),
        };
        let Value::Object(index) = index else {
            continue;
        };
        for (field, time) in index {
            let (Some(id), Some(time)) = (id_of(&field), time.as_f64()) else {
                continue;
            };
            if time <= at {
                due.push((time, id));
            }
        }
    }
    due.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    due.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(due.into_iter().map(|(_, id)| id).collect())
}
