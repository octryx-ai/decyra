//! Held contributions on a redis datasource in its native layout
//! (`decyra_module_redis::pending`): one script per add or take, atomic,
//! and one pipelined `HGETALL` per overlay read.

use std::sync::Arc;
use std::time::Instant;

use decyra_module_redis::{PendingAdd, RedisStore, Which};
use decyra_sdk::{StateError, async_trait};
use serde_json::Value;

use super::{HeldChanges, HeldEntries, Hold, Pick, Taken};

pub struct RedisHeld(Arc<RedisStore>);

impl RedisHeld {
    #[must_use]
    pub fn new(server: Arc<RedisStore>) -> Self {
        Self(server)
    }
}

/// A profile hash: the evaluated key must be text on redis.
fn text(key: &Value) -> Result<String, StateError> {
    match key {
        Value::String(key) => Ok(key.clone()),
        other => Err(StateError::Invalid(format!(
            "a pending key on redis must be text, got {other}"
        ))),
    }
}

fn parse(text: &str) -> Result<Value, StateError> {
    serde_json::from_str(text).map_err(|e| StateError::Backend(e.to_string()))
}

#[async_trait]
impl HeldEntries for RedisHeld {
    async fn hold(&self, entry: &Hold<'_>, deadline: Instant) -> Result<(), StateError> {
        let parts = (entry.parts.iter())
            .map(|(key, change)| Ok((text(key)?, change.to_string())))
            .collect::<Result<Vec<_>, StateError>>()?;
        let data = entry.data.map(Value::to_string);
        let add = PendingAdd {
            id: entry.id,
            due: entry.due,
            due_set: entry.due_set,
            ttl: entry.ttl,
            parts: &parts,
            changes: &entry.changes.to_string(),
            data: data.as_deref(),
        };
        self.0.pending_add(&add, deadline).await
    }

    async fn take(&self, pick: &Pick<'_>, deadline: Instant) -> Result<Vec<Taken>, StateError> {
        let which = match pick {
            Pick::Ids(ids) => Which::Ids(ids),
            Pick::DueBy { set, at, limit } => Which::DueBy {
                set,
                at: *at,
                limit: *limit,
            },
        };
        let taken = self.0.pending_take(&which, deadline).await?;
        (taken.into_iter())
            .map(|(id, changes, data)| {
                let data = data.as_deref().map(parse).transpose()?;
                let changes = parse(&changes)?;
                Ok(Taken { id, changes, data })
            })
            .collect()
    }

    async fn read(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<HeldChanges>, StateError> {
        let keys = keys.iter().map(text).collect::<Result<Vec<_>, _>>()?;
        let hashes = self.0.pending_read(&keys, deadline).await?;
        (hashes.into_iter())
            .map(|hash| {
                (hash.into_iter())
                    .map(|(id, change)| Ok((id, parse(&change)?)))
                    .collect()
            })
            .collect()
    }
}
