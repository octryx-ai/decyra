//! Checks with concurrent callers: takers, counters, writers, event ids
//! delivered twice, lease contention, and what a partial update keeps.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::JoinSet;

use super::{Keys, deadline, now, put, version};
use crate::path::Path;
use crate::state::{Condition, StateStore, Step, modify};

/// Runs `task(i)` on `n` tasks at once; the results in no particular order.
async fn all<T, F, Fut>(store: &Arc<dyn StateStore>, n: usize, task: F) -> Vec<T>
where
    T: Send + 'static,
    F: Fn(Arc<dyn StateStore>, usize) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    let mut set = JoinSet::new();
    for i in 0..n {
        set.spawn(task(Arc::clone(store), i));
    }
    set.join_all().await
}

/// Of eight takers exactly one gets the value; a second take gets nothing.
pub(super) async fn takes(name: &str, store: &Arc<dyn StateStore>, keys: &Keys) {
    assert!(store.takes(), "{name}: take is not supported");
    let key = keys.key("take");
    put(
        store.as_ref(),
        &key,
        &json!({"ctx": 7}),
        None,
        Some(now() + 60),
    )
    .await;
    let taken = all(store, 8, |s, _| {
        let key = key.clone();
        async move { s.take(&key, deadline()).await.unwrap() }
    })
    .await;
    let got: Vec<_> = taken.into_iter().flatten().collect();
    assert_eq!(got.len(), 1, "{name}: exactly one taker");
    assert_eq!(got[0].value, json!({"ctx": 7}), "{name}: taken value");
    let again = store.take(&key, deadline()).await.unwrap();
    assert_eq!(again, None, "{name}: redelivered take");
}

fn counter() -> Vec<Step> {
    let path = Path::parse("n").unwrap();
    vec![Step::IncrementFrom(path, json!(1), json!(100_000))]
}

/// Every caller gets its own number, atomically with the increment.
pub(super) async fn counters(name: &str, store: &Arc<dyn StateStore>, keys: &Keys) {
    let key = keys.key("counter");
    let numbers = all(store, 8, |s, _| {
        let key = key.clone();
        async move {
            let mut got = Vec::new();
            for _ in 0..5 {
                let value = s.update_returning(&key, &counter(), None, deadline()).await;
                got.push(value.unwrap().unwrap()["n"].as_i64().unwrap());
            }
            got
        }
    })
    .await;
    let unique: BTreeSet<i64> = numbers.into_iter().flatten().collect();
    assert_eq!(unique.len(), 40, "{name}: one number per caller");
    assert_eq!(unique.first(), Some(&100_001), "{name}: first number");
    assert_eq!(unique.last(), Some(&100_040), "{name}: no gaps here");
    let stale = Some(Condition::VersionIs(1));
    let refused = store
        .update_returning(&key, &counter(), stale, deadline())
        .await;
    assert_eq!(refused.unwrap(), None, "{name}: update condition");
    let steps = [
        // Top level: DynamoDB `native` sets a nested path only below an
        // existing map.
        Step::Set(Path::parse("b").unwrap(), json!("x")),
        Step::Remove(Path::parse("n").unwrap()),
    ];
    let after = store.update_returning(&key, &steps, None, deadline()).await;
    assert_eq!(
        after.unwrap(),
        Some(json!({"b": "x"})),
        "{name}: set and remove"
    );
    assert_eq!(
        version(store.as_ref(), &key).await,
        Some(41),
        "{name}: counter version"
    );
}

/// Two writers merging into one value lose no update.
pub(super) async fn writers(name: &str, store: &Arc<dyn StateStore>, keys: &Keys) {
    let key = keys.key("writers");
    all(store, 2, |s, _| {
        let key = key.clone();
        async move {
            for _ in 0..25 {
                modify(
                    s.as_ref(),
                    &key,
                    crate::Stamp::default(),
                    deadline(),
                    |old| {
                        let n = old.and_then(|v| v["n"].as_i64()).unwrap_or(0);
                        Ok(json!({"n": n + 1}))
                    },
                )
                .await
                .unwrap();
            }
        }
    })
    .await;
    let read = store.get(&key, deadline()).await.unwrap().unwrap();
    assert_eq!(read.value, json!({"n": 50}), "{name}: no lost update");
    assert_eq!(read.version, 50, "{name}: one version per write");
}

/// Event ids kept with the value: a redelivered event counts once, also
/// when two writers deliver overlapping events at the same time.
pub(super) async fn event_ids(name: &str, store: &Arc<dyn StateStore>, keys: &Keys) {
    let key = keys.key("events");
    all(store, 2, |s, writer| {
        let key = key.clone();
        async move {
            for event in (writer * 10)..(writer * 10 + 20) {
                modify(
                    s.as_ref(),
                    &key,
                    crate::Stamp::default(),
                    deadline(),
                    |old| Ok(merge_event(old, event)),
                )
                .await
                .unwrap();
            }
        }
    })
    .await;
    let read = store.get(&key, deadline()).await.unwrap().unwrap();
    assert_eq!(read.value["count"], json!(30), "{name}: each event once");
    assert_eq!(
        read.value["ids"].as_array().map(Vec::len),
        Some(30),
        "{name}: ids"
    );
}

fn merge_event(old: Option<&Value>, event: usize) -> Value {
    let mut value = old
        .cloned()
        .unwrap_or_else(|| json!({"count": 0, "ids": []}));
    let ids = value["ids"].as_array().cloned().unwrap_or_default();
    if !ids.contains(&json!(event)) {
        value["count"] = json!(value["count"].as_i64().unwrap_or(0) + 1);
        value["ids"].as_array_mut().unwrap().push(json!(event));
    }
    value
}

/// An owner takes, extends and releases; nobody else releases it; of
/// eight contenders one wins.
pub(super) async fn leases(name: &str, store: &Arc<dyn StateStore>, keys: &Keys) {
    assert!(store.leases(), "{name}: leases not supported");
    let (key, s, until) = (keys.key("lease"), store.as_ref(), now() + 60);
    let lease = |owner: &'static str| s.lease(&key, owner, until, deadline());
    assert!(lease("a").await.unwrap(), "{name}: free lease");
    assert!(!lease("b").await.unwrap(), "{name}: held lease");
    assert!(lease("a").await.unwrap(), "{name}: extended lease");
    assert!(
        !s.release(&key, "b", deadline()).await.unwrap(),
        "{name}: foreign release"
    );
    assert!(
        s.release(&key, "a", deadline()).await.unwrap(),
        "{name}: release"
    );
    assert!(lease("b").await.unwrap(), "{name}: lease after release");
    let key = keys.key("contended");
    let won = all(store, 8, |s, i| {
        let key = key.clone();
        async move {
            s.lease(&key, &format!("pod{i}"), until, deadline())
                .await
                .unwrap()
        }
    })
    .await;
    assert_eq!(
        won.iter().filter(|w| **w).count(),
        1,
        "{name}: one lease holder"
    );
}

/// Waits for short expiries: an expired lease is free for another owner;
/// a partial update keeps the item's expiry.
pub(super) async fn timed(name: &str, store: &dyn StateStore, keys: &Keys) {
    let (lease, item) = (keys.key("short-lease"), keys.key("short-item"));
    // Two seconds: whole-second expiries can end well under one second
    // after they are set, too soon on a loaded machine.
    let soon = now() + 2;
    assert!(store.lease(&lease, "a", soon, deadline()).await.unwrap());
    put(store, &item, &json!({"n": 1}), None, Some(soon)).await;
    let bumped = store
        .update_returning(&item, &counter(), None, deadline())
        .await;
    assert_eq!(
        bumped.unwrap(),
        Some(json!({"n": 2})),
        "{name}: update of a live item"
    );
    tokio::time::sleep(Duration::from_millis(3_100)).await;
    assert_eq!(
        version(store, &item).await,
        None,
        "{name}: update kept the expiry"
    );
    let taken = store
        .lease(&lease, "b", now() + 60, deadline())
        .await
        .unwrap();
    assert!(taken, "{name}: expired lease taken over");
    assert!(
        !store.release(&lease, "a", deadline()).await.unwrap(),
        "{name}: stale release"
    );
}
