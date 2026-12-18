//! A record cache in front of a versioned state store (see
//! docs/concepts/state-layer.md). Copies are kept by version: an older copy
//! never replaces a newer one, so readers and writers may offer in any order.

use std::time::Instant;

use async_trait::async_trait;
use serde_json::Value;

use crate::state::{Record, StateError};

/// A copy to keep until `expires_at` (epoch seconds).
#[derive(Debug, Clone, PartialEq)]
pub struct CachedCopy {
    pub key: Value,
    pub record: Record,
    pub expires_at: i64,
}

#[async_trait]
pub trait RecordCache: Send + Sync {
    /// One entry per key, in input order; `None` where nothing is cached.
    async fn get_many(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Option<Record>>, StateError>;

    /// Keeps each copy unless the same or a newer version is cached.
    async fn offer(&self, copies: &[CachedCopy], deadline: Instant) -> Result<(), StateError>;

    /// Drops the copies of `keys`.
    async fn forget(&self, keys: &[Value], deadline: Instant) -> Result<(), StateError>;

    /// Problems of the server setup for a cache, e.g. no memory limit.
    async fn check(&self, _deadline: Instant) -> Result<Vec<String>, StateError> {
        Ok(Vec::new())
    }
}
