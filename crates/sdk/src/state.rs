//! The state-store contract shared by all backends.
//! See docs/concepts/state-layer.md.

use std::time::Instant;

use async_trait::async_trait;
use serde_json::Value;

use crate::path::Path;

#[cfg(feature = "conformance")]
pub mod conformance;
mod encrypted;
mod lease;
mod versions;

pub use encrypted::{EncryptedStore, Encryption, FIELD as ENCRYPTED_FIELD};
pub use lease::lease_value;
pub use versions::{apply_steps, holds, modify, planned_update, strict};

/// A stored value with its version; 0 means "not versioned yet".
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub value: Value,
    pub version: u64,
}

/// A stored item that exists but does not decode (e.g. bytes of another
/// format). Plain reads fail on it; only `get_checked` and
/// `batch_get_checked` hand it out, for readers that can rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corrupt {
    pub version: u64,
    /// Why it does not decode; never the content.
    pub error: String,
    pub raw: Vec<u8>,
}

impl Corrupt {
    /// What a plain read fails with.
    #[must_use]
    pub fn into_error(self) -> StateError {
        StateError::Backend(format!("stored item does not decode: {}", self.error))
    }
}

/// Outcome per key of a batch read, with the version as `get` gives it.
/// Unresolved is never the same as missing.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyResult {
    Found(Record),
    Missing,
    Unresolved(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Exists,
    NotExists,
    VersionIs(u64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Set(Path, Value),
    Increment(Path, Value),
    /// Increment by the first value; a missing value starts at the second
    /// (e.g. case numbers from 100000).
    IncrementFrom(Path, Value, Value),
    Remove(Path),
}

/// Item times a write sets, in epoch seconds. A store that cannot keep a
/// given time rejects the write instead of dropping it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stamp {
    /// When the content changed, e.g. the time of the event that changed it.
    pub updated_at: Option<i64>,
    /// From then on the item counts as missing.
    pub expires_at: Option<i64>,
}

/// A failed condition is a result, not an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Applied,
    ConditionFailed,
}

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("deadline exceeded")]
    Timeout,
    #[error("backend: {0}")]
    Backend(String),
    /// The backend has no room for the write (e.g. Redis at `maxmemory`
    /// without eviction); reads still work.
    #[error("full: {0}")]
    Full(String),
}

/// Keys are config-derived JSON: a scalar for single-attribute keys or an
/// object naming every key attribute.
/// What a store guarantees; node modules check this when they compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreCapabilities {
    /// `update` can change single fields atomically.
    pub partial_update: bool,
    /// Versions are tracked, so `VersionIs` and `modify` are safe.
    pub versioned: bool,
    /// A write may carry `Stamp::expires_at`; the item then counts as missing.
    pub expiring: bool,
}

#[async_trait]
pub trait StateStore: Send + Sync {
    fn capabilities(&self) -> StoreCapabilities;

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError>;

    /// One result per input key, in input order.
    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError>;

    /// Replaces the value. Every applied write sets the version one past
    /// the live stored one (1 when there is none, also over an expired item).
    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError>;

    /// `put` without a condition that gives the live value it replaced
    /// (`None` when there was none), in one round trip where the store can
    /// (`MongoDB` `findOneAndUpdate`). This default reads, then writes.
    async fn put_replacing(
        &self,
        key: &Value,
        value: &Value,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        let old = self.get_consistent(key, deadline).await?;
        self.put(key, value, None, stamp, deadline).await?;
        Ok(old)
    }

    /// Applies steps atomically (creating the value if absent) and bumps the
    /// version; the item keeps its expiry.
    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError>;

    /// `get`, but an item that does not decode is `Err(Corrupt)` instead of
    /// a failed read. Stores that always decode keep this default.
    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        Ok(Ok(self.get(key, deadline).await?))
    }

    /// `batch_get`, but an item that does not decode is `Err(Corrupt)` for
    /// its key instead of failing the whole read.
    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        Ok(self
            .batch_get(keys, deadline)
            .await?
            .into_iter()
            .map(Ok)
            .collect())
    }

    /// Reads the newest write for sure (e.g. `DynamoDB` `ConsistentRead`).
    /// Stores that always do keep this default.
    async fn get_consistent(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        self.get(key, deadline).await
    }

    /// Whether `take` works; node modules check this when they compile.
    fn takes(&self) -> bool {
        false
    }

    /// Reads and deletes the value in one atomic step (`None` when there
    /// is none): of two concurrent takers exactly one gets it, e.g. the
    /// context a request left for the advice of the same transaction.
    async fn take(&self, _key: &Value, _deadline: Instant) -> Result<Option<Record>, StateError> {
        Err(StateError::Invalid(
            "this store cannot take (read and delete in one step)".into(),
        ))
    }

    /// `update` in the same atomic step giving the value after the write
    /// (`None` when the condition failed), e.g. the number a counter gave.
    async fn update_returning(
        &self,
        _key: &Value,
        _steps: &[Step],
        _condition: Option<Condition>,
        _deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        Err(StateError::Invalid(
            "this store cannot return the value of an update".into(),
        ))
    }

    /// Whether `lease` and `release` work; the default needs versions and
    /// expiry.
    fn leases(&self) -> bool {
        let caps = self.capabilities();
        caps.versioned && caps.expiring
    }

    /// Takes the lease on `key` for `owner`, or extends it, until
    /// `expires_at` (epoch seconds): true when `owner` holds it now. An
    /// expired lease is free. Of concurrent takers at most one gets it. The
    /// default reads and writes conditionally (two round trips); stores
    /// override it with one.
    async fn lease(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        lease::acquire(self, key, owner, expires_at, deadline).await
    }

    /// Ends the lease when `owner` holds it (true); a lease another owner
    /// took after this one expired stays.
    async fn release(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        lease::release(self, key, owner, deadline).await
    }
}
