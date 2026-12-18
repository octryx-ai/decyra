//! Writes of the state store, each one script call: conditional puts,
//! updates as read and versioned write (the value is one encoded field),
//! take, and leases with their owner.

use std::time::Instant;

use decyra_sdk::{Condition, Record, Stamp, StateError, Step, WriteOutcome, planned_update};
use serde_json::Value;

use crate::store::{RedisStore, within};

impl RedisStore {
    /// `put`; with `keep` the item keeps its expiry and update time.
    pub(crate) async fn write(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        keep: bool,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let (kind, expected) = match condition {
            None => ("none", 0),
            Some(Condition::Exists) => ("exists", 0),
            Some(Condition::NotExists) => ("absent", 0),
            Some(Condition::VersionIs(v)) => ("version", v),
        };
        let time = |t: Option<i64>| t.map_or_else(String::new, |t| t.to_string());
        let mut invocation = self.scripts.put.key(self.key(key)?);
        invocation
            .arg(kind)
            .arg(expected)
            .arg(self.encode(value)?)
            .arg(time(stamp.updated_at))
            .arg(time(stamp.expires_at))
            .arg(if keep { "keep" } else { "" });
        let mut connection = self.connection.clone();
        let applied: i64 = within(deadline, invocation.invoke_async(&mut connection)).await?;
        Ok(if applied == 1 {
            WriteOutcome::Applied
        } else {
            WriteOutcome::ConditionFailed
        })
    }

    /// Read, apply, write guarded by the version read; again on a
    /// concurrent write, until `deadline`.
    pub(crate) async fn update_value(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        loop {
            let current = decyra_sdk::StateStore::get(self, key, deadline).await?;
            let Some((value, guard)) = planned_update(current.as_ref(), steps, condition)? else {
                return Ok(None);
            };
            let stamp = Stamp::default();
            let written = self.write(key, &value, Some(guard), stamp, true, deadline);
            if written.await? == WriteOutcome::Applied {
                return Ok(Some(value));
            }
            if Instant::now() >= deadline {
                return Err(StateError::Timeout);
            }
        }
    }

    pub(crate) async fn take_value(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        let invocation = self.scripts.take.key(self.key(key)?);
        let mut connection = self.connection.clone();
        let row: Option<(Vec<u8>, Option<u64>)> =
            within(deadline, invocation.invoke_async(&mut connection)).await?;
        let Some((bytes, version)) = row else {
            return Ok(None);
        };
        crate::store::record(Some(bytes), version).map_err(decyra_sdk::Corrupt::into_error)
    }

    pub(crate) async fn lease_key(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let mut invocation = self.scripts.lease.key(self.key(key)?);
        let value = self.encode(&decyra_sdk::lease_value(owner))?;
        invocation.arg(owner).arg(value).arg(expires_at);
        let mut connection = self.connection.clone();
        let taken: i64 = within(deadline, invocation.invoke_async(&mut connection)).await?;
        Ok(taken == 1)
    }

    pub(crate) async fn release_key(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let mut invocation = self.scripts.release.key(self.key(key)?);
        invocation.arg(owner);
        let mut connection = self.connection.clone();
        let released: i64 = within(deadline, invocation.invoke_async(&mut connection)).await?;
        Ok(released == 1)
    }
}
