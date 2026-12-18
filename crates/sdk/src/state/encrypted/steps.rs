//! `update` on an encrypted store: the store cannot apply steps to a value
//! it only holds encrypted, so the value is read, changed here and written
//! back under the version it was read with, retried until the deadline.
//! The write is an `update` of the encrypted field (the item keeps its
//! expiry); only a stored value that is not an object (a plain value of
//! before) is replaced with `put`.

use std::time::Instant;

use serde_json::Value;

use super::{EncryptedStore, FIELD};
use crate::path::Path;
use crate::state::{Condition, Stamp, StateError, Step, WriteOutcome, planned_update};

/// Applies `steps` under `condition`: the value after the write, `None`
/// when the condition does not hold.
pub(super) async fn apply(
    store: &EncryptedStore,
    key: &Value,
    steps: &[Step],
    condition: Option<Condition>,
    deadline: Instant,
) -> Result<Option<Value>, StateError> {
    let versioned = store.inner.capabilities().versioned;
    loop {
        let raw = store.inner.get_consistent(key, deadline).await?;
        let current = (raw.clone())
            .map(|r| store.encryption.record(r))
            .transpose()?;
        let Some((value, guard)) = planned_update(current.as_ref(), steps, condition)? else {
            return Ok(None);
        };
        let sealed = store.encryption.seal(&value)?;
        let guard = versioned.then_some(guard);
        let written = if let Some(steps) = replacing(raw.as_ref().map(|r| &r.value), &sealed) {
            store.inner.update(key, &steps, guard, deadline).await?
        } else {
            let stamp = Stamp::default();
            store
                .inner
                .put(key, &sealed, guard, stamp, deadline)
                .await?
        };
        if written == WriteOutcome::Applied {
            return Ok(Some(value));
        }
        // The version moved on: a condition on the old one fails for good.
        if matches!(condition, Some(Condition::VersionIs(_))) {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(StateError::Timeout);
        }
    }
}

/// The steps that turn the stored `old` into `sealed`: set the encrypted
/// field, remove every other field (of a plain value of before). `None`
/// when steps cannot reach it: `old` is not an object or has a field no
/// path can name.
fn replacing(old: Option<&Value>, sealed: &Value) -> Option<Vec<Step>> {
    let field = Path::parse(FIELD).ok()?;
    let mut steps = vec![Step::Set(field, sealed.get(FIELD)?.clone())];
    let Some(old) = old else {
        return Some(steps);
    };
    for name in old.as_object()?.keys().filter(|n| *n != FIELD) {
        steps.push(Step::Remove(Path::parse(name).ok()?));
    }
    Some(steps)
}
