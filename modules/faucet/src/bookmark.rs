//! The stored position of a `faucet` trigger, doubling as its lease:
//! `{position, holder, until}`. Every write is version-checked, so only one
//! holder consumes; a holder that stops writing loses the lease at `until`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use decyra_sdk::{Condition, Stamp, StateStore, WriteOutcome};
use serde_json::{Value, json};

#[derive(Clone)]
pub struct Bookmark {
    pub store: Arc<dyn StateStore>,
    pub key: Value,
    pub lease: Duration,
}

/// The held lease: the position to continue from and the version to write with.
pub struct Claim {
    pub position: Value,
    version: u64,
}

impl Bookmark {
    /// Takes or renews the lease; `None` while another holder has it.
    pub async fn claim(&self, me: &str) -> Result<Option<Claim>, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stored = self
            .store
            .get(&self.key, deadline)
            .await
            .map_err(|e| e.to_string())?;
        let (position, condition, version) = match &stored {
            Some(record) => {
                let holder = record.value["holder"].as_str().unwrap_or_default();
                let until = record.value["until"].as_u64().unwrap_or(0);
                if holder != me && until > now_ms() {
                    return Ok(None);
                }
                (
                    record.value["position"].clone(),
                    Condition::VersionIs(record.version),
                    record.version + 1,
                )
            }
            None => (Value::Null, Condition::NotExists, 1),
        };
        let value = self.value(me, &position);
        let outcome = self
            .store
            .put(
                &self.key,
                &value,
                Some(condition),
                Stamp::default(),
                deadline,
            )
            .await;
        Ok(
            (outcome.map_err(|e| e.to_string())? == WriteOutcome::Applied)
                .then_some(Claim { position, version }),
        )
    }

    /// Stores the new position; fails when the lease was lost meanwhile.
    pub async fn advance(
        &self,
        me: &str,
        claim: &mut Claim,
        position: Value,
    ) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let value = self.value(me, &position);
        let condition = Some(Condition::VersionIs(claim.version));
        let outcome = self
            .store
            .put(&self.key, &value, condition, Stamp::default(), deadline)
            .await;
        match outcome.map_err(|e| e.to_string())? {
            WriteOutcome::Applied => {
                claim.version += 1;
                Ok(())
            }
            WriteOutcome::ConditionFailed => {
                Err("lease lost while processing; records may run again".into())
            }
        }
    }

    fn value(&self, me: &str, position: &Value) -> Value {
        let until = now_ms() + u64::try_from(self.lease.as_millis()).unwrap_or(u64::MAX);
        json!({"position": position, "holder": me, "until": until})
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Unique per trigger: pod name, process, start time and a counter (two
/// triggers may start within one clock tick).
pub fn holder() -> String {
    static STARTED: AtomicU64 = AtomicU64::new(0);
    let n = STARTED.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let host = std::env::var("HOSTNAME").unwrap_or_default();
    format!("{host}-{}-{nanos}-{n}", std::process::id())
}
