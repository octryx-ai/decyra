//! One conformance suite for every state store (feature `conformance`):
//! the same checks against memory, Redis, MongoDB and `DynamoDB`, so an
//! installation can choose any one of them for all state. A failed check
//! panics with the store's name. `measure` times the operations.

mod concurrent;
mod encrypted;
mod measure;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{Condition, KeyResult, Record, Stamp, StateStore, WriteOutcome};

pub use encrypted::{encrypted, encrypted_suite};
pub use measure::{Measured, measure};

/// Keys of one run: unique, so runs never share items.
#[derive(Clone)]
pub(crate) struct Keys(String);

impl Keys {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(format!("cf{}-{}-{n}", now_ms(), std::process::id()))
    }

    pub(crate) fn key(&self, name: &str) -> Value {
        Value::String(format!("{}:{name}", self.0))
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

pub(crate) fn now() -> i64 {
    i64::try_from(now_ms() / 1000).unwrap_or(i64::MAX)
}

pub(crate) fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

pub(crate) async fn put(
    store: &dyn StateStore,
    key: &Value,
    value: &Value,
    condition: Option<Condition>,
    expires_at: Option<i64>,
) -> WriteOutcome {
    let stamp = Stamp {
        updated_at: None,
        expires_at,
    };
    (store.put(key, value, condition, stamp, deadline()).await)
        .unwrap_or_else(|e| panic!("put: {e}"))
}

pub(crate) async fn version(store: &dyn StateStore, key: &Value) -> Option<u64> {
    let read = store.get_consistent(key, deadline()).await;
    read.unwrap_or_else(|e| panic!("get: {e}"))
        .map(|r| r.version)
}

/// Every check against `store`; `name` labels a failure.
///
/// # Panics
/// When `store` breaks the contract.
pub async fn suite(name: &str, store: Arc<dyn StateStore>) {
    let keys = Keys::new();
    let s = store.as_ref();
    batch_reads(name, s, &keys).await;
    versions(name, s, &keys).await;
    expiry(name, s, &keys).await;
    replacing(name, s, &keys).await;
    concurrent::takes(name, &store, &keys).await;
    concurrent::counters(name, &store, &keys).await;
    concurrent::writers(name, &store, &keys).await;
    concurrent::event_ids(name, &store, &keys).await;
    concurrent::leases(name, &store, &keys).await;
    concurrent::timed(name, s, &keys).await;
}

/// One result per key in input order, duplicates and missing keys included.
async fn batch_reads(name: &str, store: &dyn StateStore, keys: &Keys) {
    let found = |n: i64| {
        KeyResult::Found(Record {
            value: json!({"n": n}),
            version: 1,
        })
    };
    let mut wanted = Vec::new();
    for i in 0..30 {
        let key = keys.key(&format!("batch{i}"));
        put(
            store,
            &key,
            &json!({"n": i}),
            Some(Condition::NotExists),
            None,
        )
        .await;
        wanted.push(key);
    }
    wanted.insert(3, keys.key("absent"));
    wanted.push(keys.key("batch0"));
    let read = store.batch_get(&wanted, deadline()).await;
    let read = read.unwrap_or_else(|e| panic!("{name}: batch_get: {e}"));
    assert_eq!(read.len(), 32, "{name}: one result per key");
    assert_eq!(read[0], found(0), "{name}: first key");
    assert_eq!(read[3], KeyResult::Missing, "{name}: missing key");
    assert_eq!(read[4], found(3), "{name}: order kept");
    assert_eq!(read[31], found(0), "{name}: duplicate key");
}

/// Conditions decide; every applied write moves the version on by one.
async fn versions(name: &str, store: &dyn StateStore, keys: &Keys) {
    use WriteOutcome::{Applied, ConditionFailed};
    let key = keys.key("versions");
    let steps = [
        (Some(Condition::Exists), ConditionFailed, None),
        (Some(Condition::VersionIs(1)), ConditionFailed, None),
        (Some(Condition::NotExists), Applied, Some(1)),
        (Some(Condition::NotExists), ConditionFailed, Some(1)),
        (Some(Condition::VersionIs(9)), ConditionFailed, Some(1)),
        (Some(Condition::VersionIs(1)), Applied, Some(2)),
        // A redelivered write with the version it read fails.
        (Some(Condition::VersionIs(1)), ConditionFailed, Some(2)),
        (Some(Condition::Exists), Applied, Some(3)),
        (None, Applied, Some(4)),
    ];
    for (i, (condition, outcome, after)) in steps.into_iter().enumerate() {
        let written = put(store, &key, &json!({"step": i}), condition, None).await;
        assert_eq!(written, outcome, "{name}: write {i} ({condition:?})");
        assert_eq!(
            version(store, &key).await,
            after,
            "{name}: version after write {i}"
        );
    }
    let read = store.get(&key, deadline()).await.unwrap();
    assert_eq!(
        read.map(|r| r.value),
        Some(json!({"step": 8})),
        "{name}: last value"
    );
}

/// An expired item counts as missing everywhere, also for `NotExists`.
async fn expiry(name: &str, store: &dyn StateStore, keys: &Keys) {
    let key = keys.key("expired");
    let past = Some(now() - 1);
    put(store, &key, &json!({"n": 1}), None, past).await;
    assert_eq!(version(store, &key).await, None, "{name}: expired read");
    let batch = store
        .batch_get(std::slice::from_ref(&key), deadline())
        .await;
    assert_eq!(
        batch.unwrap(),
        vec![KeyResult::Missing],
        "{name}: expired in batch"
    );
    if store.takes() {
        let taken = store.take(&key, deadline()).await.unwrap();
        assert_eq!(taken, None, "{name}: expired take");
    }
    let written = put(
        store,
        &key,
        &json!({"n": 2}),
        Some(Condition::NotExists),
        None,
    )
    .await;
    assert_eq!(
        written,
        WriteOutcome::Applied,
        "{name}: notExists over expired"
    );
    assert_eq!(version(store, &key).await, Some(1), "{name}: fresh version");
}

/// `put_replacing` writes like `put` and gives the live value it replaced:
/// none at first, the previous value after, none over an expired one.
async fn replacing(name: &str, store: &dyn StateStore, keys: &Keys) {
    let key = keys.key("replacing");
    let swap = |value: Value, expires_at: Option<i64>| {
        let stamp = Stamp {
            updated_at: None,
            expires_at,
        };
        let key = key.clone();
        async move {
            (store.put_replacing(&key, &value, stamp, deadline()).await)
                .unwrap_or_else(|e| panic!("put_replacing: {e}"))
                .map(|r| r.value)
        }
    };
    assert_eq!(
        swap(json!({"n": 1}), None).await,
        None,
        "{name}: first replace"
    );
    assert_eq!(
        swap(json!({"n": 2}), Some(now() - 1)).await,
        Some(json!({"n": 1})),
        "{name}: replaced value"
    );
    assert_eq!(
        swap(json!({"n": 3}), None).await,
        None,
        "{name}: over expired"
    );
    let read = store.get_consistent(&key, deadline()).await.unwrap();
    assert_eq!(
        read.map(|r| r.value),
        Some(json!({"n": 3})),
        "{name}: written value"
    );
}
