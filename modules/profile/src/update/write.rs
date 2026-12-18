//! One profile's write: replaced as a whole (with `ifVersion` only over
//! that version), or read, merged and written conditional on the read
//! version. After a conflict the profile is read again consistently, after
//! a short jittered pause that grows, at most `maxAttempts` times.

use std::time::{Duration, Instant};

use decyra_sdk::{Condition, Record, Stamp, WriteOutcome};
use serde_json::Value;

use super::once::{Plan, plan};
use super::{Change, Mode, Patterns, Update, stamp};
use crate::corrupt::{OnCorrupt, decode_error};
use crate::item::store_key;
use crate::prefetch::First;

/// First pause after a conflict; doubled per attempt up to `MAX_PAUSE`.
const FIRST_PAUSE: Duration = Duration::from_millis(2);
const MAX_PAUSE: Duration = Duration::from_millis(20);

/// What the write of one profile did.
#[derive(Default)]
pub(super) struct Outcome {
    pub written: bool,
    /// A corrupt stored profile was started again.
    pub rebuilt: bool,
    /// Contributions with an `eventId` applied before.
    pub skipped: usize,
    /// `ifVersion` did not match the stored version; nothing written.
    pub conflict: bool,
}

impl Update {
    /// Read (the batch's answer first, if any), merge, write with the read
    /// version; again on a conflict.
    pub(super) async fn write<'c>(
        &self,
        change: &'c Change,
        at: &Patterns<'_>,
        ttl: Option<f64>,
        deadline: Instant,
        first: First,
    ) -> Result<(&'c Change, Outcome), String> {
        let key = store_key(at.key, &change.profile, &change.entity);
        if self.mode == Mode::Replace {
            let stamp = stamp(&self.target.schema, &change.profile, &change.time, ttl);
            let outcome = self.replace(change, &key, stamp, deadline);
            return Ok((change, outcome.await?));
        }
        let mut stored = match first {
            First::Batch(stored) => stored,
            First::Read => {
                let read = self.target.store.get_checked(&key, deadline).await;
                crate::corrupt::found(read.map_err(|e| e.to_string())?)
            }
        };
        for attempt in 1..=self.max_attempts {
            let written = self.attempt(change, at, (&key, stored.as_ref()), ttl, deadline);
            if let Some(outcome) = written.await? {
                return Ok((change, outcome));
            }
            if attempt == self.max_attempts {
                break;
            }
            let pause = pause(attempt);
            if Instant::now() + pause >= deadline {
                return Err("deadline exceeded".into());
            }
            tokio::time::sleep(pause).await;
            // An eventually consistent read could see the old version again.
            let read = self.target.store.get_consistent(&key, deadline).await;
            stored = read.map_err(|e| e.to_string())?;
        }
        Err(format!(
            "profile '{}' of '{}': still a write conflict after {} attempts (maxAttempts)",
            change.profile, change.entity, self.max_attempts
        ))
    }

    /// The whole profile, with `ifVersion` only over that stored version.
    async fn replace(
        &self,
        change: &Change,
        key: &Value,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<Outcome, String> {
        let condition = match change.if_version {
            _ if change.if_version.is_some() && !self.target.store.capabilities().versioned => {
                return Err("ifVersion needs a versioned datasource (versionField)".into());
            }
            Some(0) => Some(Condition::NotExists),
            Some(version) => Some(Condition::VersionIs(version)),
            None => None,
        };
        let fields = self.target.schema.select(&change.profile, &change.fields)?;
        let put = (self.target.store).put(key, &fields, condition, stamp, deadline);
        let applied = put.await.map_err(|e| e.to_string())? == WriteOutcome::Applied;
        Ok(Outcome {
            written: applied,
            conflict: !applied,
            ..Outcome::default()
        })
    }

    /// One conditional write over `stored`: `Some` when applied or when
    /// nothing is left to write, `None` on a conflict.
    async fn attempt(
        &self,
        change: &Change,
        at: &Patterns<'_>,
        (key, stored): (&Value, Option<&Record>),
        ttl: Option<f64>,
        deadline: Instant,
    ) -> Result<Option<Outcome>, String> {
        let current = stored.map(|record| &record.value);
        let readable = current.filter(|v| decode_error(v).is_none());
        let plan = plan(&self.target.schema, change, readable)?;
        if plan.idle {
            let skipped = plan.skipped;
            return Ok(Some(Outcome {
                skipped,
                ..Outcome::default()
            }));
        }
        let condition = stored.map_or(Condition::NotExists, |r| Condition::VersionIs(r.version));
        let (merged, rebuilt) = match (self.merged(current, &change.profile, &plan), stored) {
            (Ok(merged), _) => (merged, false),
            (Err(error), Some(stored)) if self.on_corrupt == OnCorrupt::Rebuild => {
                let rebuilt = self.rebuild((change, &plan), (key, stored), &error, at, deadline);
                (rebuilt.await?, true)
            }
            (Err(error), _) => return Err(error),
        };
        let stamp = stamp(&self.target.schema, &change.profile, &plan.time, ttl);
        let put = (self.target.store).put(key, &merged, Some(condition), stamp, deadline);
        let applied = put.await.map_err(|e| e.to_string())? == WriteOutcome::Applied;
        Ok(applied.then_some(Outcome {
            written: true,
            rebuilt,
            skipped: plan.skipped,
            conflict: false,
        }))
    }

    /// The stored profile with the planned change merged in.
    fn merged(&self, current: Option<&Value>, profile: &str, plan: &Plan) -> Result<Value, String> {
        if let Some(error) = current.and_then(decode_error) {
            return Err(format!("stored profile cannot be decoded: {error}"));
        }
        (self.target.schema).apply(profile, current, &plan.fields, &plan.time)
    }

    /// The profile started again from the change, after the stored item
    /// went to the quarantine; a change that fails on its own changes
    /// nothing.
    async fn rebuild(
        &self,
        (change, plan): (&Change, &Plan),
        (key, stored): (&Value, &Record),
        error: &str,
        at: &Patterns<'_>,
        deadline: Instant,
    ) -> Result<Value, String> {
        let (schema, profile) = (&self.target.schema, change.profile.as_str());
        let fresh = schema.apply(profile, None, &plan.fields, &plan.time)?;
        if let (Some(quarantine), Some(pattern)) = (&self.quarantine, at.quarantine) {
            let kept = quarantine.keep(pattern, (change, key), stored, error, deadline);
            kept.await?;
        }
        tracing::warn!(profile, %error, "stored profile unusable; rebuilt");
        Ok(fresh)
    }
}

/// The pause after conflict number `attempt` (from 1): growing from 2 ms
/// to 20 ms, each jittered down to half, so competing writers part.
fn pause(attempt: u32) -> Duration {
    let grown = FIRST_PAUSE.saturating_mul(1 << attempt.saturating_sub(1).min(4));
    let top = grown.min(MAX_PAUSE);
    top / 2 + top.mul_f64(fastrand::f64() / 2.0)
}
