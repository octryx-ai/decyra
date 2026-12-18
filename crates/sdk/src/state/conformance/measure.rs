//! Latency of the operations every state role needs, measured from the
//! caller: a batch read of 19 profiles × 6 keys, a versioned write, a take,
//! a lease taken and released, and a counter increment.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Keys, deadline, now, put};
use crate::path::Path;
use crate::state::{Condition, StateStore, Step};

/// Latencies of one operation over the measured rounds.
#[derive(Debug, Clone)]
pub struct Measured {
    pub operation: &'static str,
    pub rounds: usize,
    pub p50: Duration,
    pub p95: Duration,
    pub mean: Duration,
}

impl std::fmt::Display for Measured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let us = |d: Duration| d.as_micros();
        write!(
            f,
            "{:<22} n={:<4} p50={:>6} µs p95={:>6} µs mean={:>6} µs",
            self.operation,
            self.rounds,
            us(self.p50),
            us(self.p95),
            us(self.mean)
        )
    }
}

fn summary(operation: &'static str, mut times: Vec<Duration>) -> Measured {
    times.sort();
    let at = |q: usize| times[(times.len() * q / 100).min(times.len() - 1)];
    let total: Duration = times.iter().sum();
    Measured {
        operation,
        rounds: times.len(),
        p50: at(50),
        p95: at(95),
        mean: total / u32::try_from(times.len()).unwrap_or(u32::MAX),
    }
}

/// `rounds` timed calls of every operation after a warm-up of ten.
///
/// # Panics
/// When a call fails.
pub async fn measure(store: Arc<dyn StateStore>, rounds: usize) -> Vec<Measured> {
    let (s, keys) = (store.as_ref(), Keys::new());
    let profiles: Vec<_> = (0..19 * 6).map(|i| keys.key(&format!("p{i}"))).collect();
    for key in &profiles {
        put(
            s,
            key,
            &json!({"count": 1, "sum": 2.5, "ids": ["e1", "e2"]}),
            None,
            None,
        )
        .await;
    }
    let mut out = Vec::new();
    out.push(
        timed("batch_get 19x6", rounds, |_| {
            s.batch_get(&profiles, deadline())
        })
        .await,
    );
    let key = keys.key("versioned");
    put(s, &key, &json!({"n": 0}), Some(Condition::NotExists), None).await;
    out.push(versioned(s, &key, rounds).await);
    out.push(takes(s, &keys, rounds).await);
    out.extend(leases(s, &keys, rounds).await);
    let steps = [Step::IncrementFrom(
        Path::parse("n").unwrap(),
        json!(1),
        json!(100_000),
    )];
    let counter = keys.key("counter");
    let increment = |_| s.update_returning(&counter, &steps, None, deadline());
    out.push(timed("increment", rounds, increment).await);
    out
}

/// Taking a held lease again (extending it), and releasing it.
async fn leases(store: &dyn StateStore, keys: &Keys, rounds: usize) -> [Measured; 2] {
    let (lease, until) = (keys.key("lease"), now() + 60);
    let taken = timed("lease", rounds, |_| {
        store.lease(&lease, "m", until, deadline())
    })
    .await;
    let mut times = Vec::new();
    for _ in 0..rounds + 10 {
        store.lease(&lease, "m", until, deadline()).await.unwrap();
        let started = Instant::now();
        store.release(&lease, "m", deadline()).await.unwrap();
        times.push(started.elapsed());
    }
    [taken, summary("release", times.split_off(10))]
}

async fn timed<T, E: std::fmt::Display, F, Fut>(
    op: &'static str,
    rounds: usize,
    call: F,
) -> Measured
where
    F: Fn(usize) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let mut times = Vec::with_capacity(rounds);
    for i in 0..rounds + 10 {
        let started = Instant::now();
        call(i).await.unwrap_or_else(|e| panic!("{op}: {e}"));
        times.push(started.elapsed());
    }
    summary(op, times.split_off(10))
}

/// Writes guarded by the version the previous write made.
async fn versioned(store: &dyn StateStore, key: &serde_json::Value, rounds: usize) -> Measured {
    let mut times = Vec::with_capacity(rounds);
    for i in 0..rounds + 10 {
        let condition = Some(Condition::VersionIs(i as u64 + 1));
        let stamp = crate::Stamp::default();
        let started = Instant::now();
        let written = store
            .put(key, &json!({"n": i}), condition, stamp, deadline())
            .await;
        times.push(started.elapsed());
        assert_eq!(
            written.unwrap(),
            crate::WriteOutcome::Applied,
            "versioned write {i}"
        );
    }
    summary("put versionIs", times.split_off(10))
}

async fn takes(store: &dyn StateStore, keys: &Keys, rounds: usize) -> Measured {
    let mut times = Vec::with_capacity(rounds);
    for i in 0..rounds + 10 {
        let key = keys.key(&format!("take{i}"));
        put(store, &key, &json!({"ctx": i}), None, Some(now() + 60)).await;
        let started = Instant::now();
        let taken = store.take(&key, deadline()).await;
        times.push(started.elapsed());
        assert!(taken.unwrap().is_some(), "take {i}");
    }
    summary("take", times.split_off(10))
}
