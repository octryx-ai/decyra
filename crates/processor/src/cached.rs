//! A state store behind a record cache. Reads take the cache first and fall
//! back to the store for every key the cache does not deliver (absent, error
//! or past its budget); the store stays the only truth. Writes go to the
//! store; a versioned write then offers its copy, any other write drops it.
//! After a failed cache call the cache is skipped for a pause, so an outage
//! costs one timeout instead of one per call.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use decyra_sdk::{
    CachedCopy, Condition, Corrupt, KeyResult, Record, RecordCache, Stamp, StateError, StateStore,
    Step, StoreCapabilities, WriteOutcome, async_trait,
};
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use serde_json::Value;
use tracing::{Instrument, field, info_span, warn};

use crate::metrics::Cache;

pub(crate) struct CachedStore {
    pub name: String,
    pub store: Arc<dyn StateStore>,
    pub cache: Arc<dyn RecordCache>,
    pub ttl_seconds: u64,
    pub timeout: Duration,
    pub pause: Duration,
    pub paused_until: Mutex<Option<Instant>>,
    pub counts: Family<Cache, Counter>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl CachedStore {
    fn count(&self, result: &'static str, n: usize) {
        let labels = Cache {
            datasource: self.name.clone(),
            result,
        };
        self.counts.get_or_create(&labels).inc_by(n as u64);
    }

    /// False during the pause after a failure (counted as `skipped`).
    fn available(&self, keys: usize) -> bool {
        let until = *self
            .paused_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let paused = until.is_some_and(|until| Instant::now() < until);
        if paused {
            self.count("skipped", keys);
        }
        !paused
    }

    fn failed(&self, what: &str, error: &StateError, keys: usize) {
        // Full: the copy is not kept, but reads still work; no pause.
        if let StateError::Full(reason) = error {
            warn!(datasource = %self.name, %reason, "cache full, copy not kept");
            self.count("full", keys);
            return;
        }
        warn!(datasource = %self.name, %error, "cache {what} failed, pausing the cache");
        self.count(
            if what == "read" {
                "error"
            } else {
                "write_error"
            },
            keys,
        );
        *self
            .paused_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + self.pause);
    }

    /// The cache's budget: its timeout, never past the caller's deadline.
    fn budget(&self, deadline: Instant) -> Instant {
        deadline.min(Instant::now() + self.timeout)
    }

    /// Cached copies; a failing cache delivers none.
    /// Traced as `cache_read` (keys, hits; `skipped` while paused).
    async fn cached(&self, keys: &[Value], deadline: Instant) -> Vec<Option<Record>> {
        let span = info_span!("cache_read", datasource = %self.name, keys = keys.len(), hits = field::Empty, skipped = field::Empty);
        if !self.available(keys.len()) {
            span.record("skipped", true);
            return vec![None; keys.len()];
        }
        let read = self.cache.get_many(keys, self.budget(deadline));
        match read.instrument(span.clone()).await {
            Ok(found) => {
                let hits = found.iter().filter(|r| r.is_some()).count();
                span.record("hits", hits);
                self.count("hit", hits);
                self.count("miss", keys.len() - hits);
                found
            }
            Err(error) => {
                self.failed("read", &error, keys.len());
                vec![None; keys.len()]
            }
        }
    }

    fn copy(&self, key: &Value, record: Record, expires_at: Option<i64>) -> CachedCopy {
        let until = now().saturating_add(i64::try_from(self.ttl_seconds).unwrap_or(i64::MAX));
        CachedCopy {
            key: key.clone(),
            record,
            expires_at: expires_at.map_or(until, |at| at.min(until)),
        }
    }

    async fn keep(&self, copies: &[CachedCopy], deadline: Instant) {
        if !self.available(copies.len()) {
            return;
        }
        if let Err(error) = self.cache.offer(copies, self.budget(deadline)).await {
            self.failed("write", &error, copies.len());
        }
    }

    /// Drops copies a write made stale; if that fails, `ttlSeconds` bounds them.
    async fn drop_copies(&self, keys: &[Value], deadline: Instant) {
        if !self.available(keys.len()) {
            return;
        }
        if let Err(error) = self.cache.forget(keys, self.budget(deadline)).await {
            self.failed("invalidation", &error, keys.len());
        }
    }
}

#[async_trait]
impl StateStore for CachedStore {
    fn capabilities(&self) -> StoreCapabilities {
        self.store.capabilities()
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        let keys = std::slice::from_ref(key);
        if let Some(record) = self.cached(keys, deadline).await.pop().flatten() {
            return Ok(Some(record));
        }
        let span = info_span!("store_read", datasource = %self.name, keys = 1);
        let record = self.store.get(key, deadline).instrument(span).await?;
        if let Some(record) = &record {
            self.keep(&[self.copy(key, record.clone(), None)], deadline)
                .await;
        }
        Ok(record)
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        decyra_sdk::strict(self.batch_get_checked(keys, deadline).await?)
    }

    /// Copies for what the cache holds; the rest from the store, where an
    /// item that does not decode stays `Err` (and is never kept).
    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        let cached = self.cached(keys, deadline).await;
        let missing: Vec<usize> = (0..keys.len()).filter(|&i| cached[i].is_none()).collect();
        let mut results: Vec<Result<KeyResult, Corrupt>> = cached
            .into_iter()
            .map(|r| Ok(r.map_or(KeyResult::Missing, KeyResult::Found)))
            .collect();
        if missing.is_empty() {
            return Ok(results);
        }
        let wanted: Vec<Value> = missing.iter().map(|&i| keys[i].clone()).collect();
        let span = info_span!("store_read", datasource = %self.name, keys = wanted.len());
        let read = self
            .store
            .batch_get_checked(&wanted, deadline)
            .instrument(span)
            .await?;
        let mut copies = Vec::new();
        for (&i, result) in missing.iter().zip(read) {
            if let Ok(KeyResult::Found(record)) = &result {
                copies.push(self.copy(&keys[i], record.clone(), None));
            }
            results[i] = result;
        }
        if !copies.is_empty() {
            self.keep(&copies, deadline).await;
        }
        Ok(results)
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let outcome = self.store.put(key, value, condition, stamp, deadline).await;
        match (&outcome, condition) {
            // Only a versioned write knows the version it made.
            (Ok(WriteOutcome::Applied), Some(Condition::VersionIs(version))) => {
                let record = Record {
                    value: value.clone(),
                    version: version + 1,
                };
                let copy = self.copy(key, record, stamp.expires_at);
                self.keep(&[copy], deadline).await;
            }
            _ => self.drop_copies(std::slice::from_ref(key), deadline).await,
        }
        outcome
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let outcome = self.store.update(key, steps, condition, deadline).await;
        self.drop_copies(std::slice::from_ref(key), deadline).await;
        outcome
    }

    /// From the store unless the cache holds it (a copy always decoded).
    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        let keys = std::slice::from_ref(key);
        let mut read = self.batch_get_checked(keys, deadline).await?;
        Ok(match read.pop() {
            Some(Ok(KeyResult::Found(record))) => Ok(Some(record)),
            Some(Err(corrupt)) => Err(corrupt),
            Some(Ok(KeyResult::Unresolved(reason))) => return Err(StateError::Backend(reason)),
            Some(Ok(KeyResult::Missing)) | None => Ok(None),
        })
    }

    fn takes(&self) -> bool {
        self.store.takes()
    }

    /// Never from the cache: the copy is dropped, the store takes.
    async fn take(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        self.drop_copies(std::slice::from_ref(key), deadline).await;
        self.store.take(key, deadline).await
    }

    /// Never from the cache: it may hold an older version.
    async fn get_consistent(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        self.store.get_consistent(key, deadline).await
    }

    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        let outcome = (self.store)
            .update_returning(key, steps, condition, deadline)
            .await;
        self.drop_copies(std::slice::from_ref(key), deadline).await;
        outcome
    }
}
