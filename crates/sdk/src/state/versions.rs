//! Helpers over the `StateStore` contract: plain batch results, steps in
//! memory, and read-modify-write with optimistic concurrency.

use std::time::Instant;

use serde_json::Value;

use super::{
    Condition, Corrupt, KeyResult, Record, Stamp, StateError, StateStore, Step, WriteOutcome,
};

/// A checked batch read as a plain one: an item that does not decode fails it.
pub fn strict(checked: Vec<Result<KeyResult, Corrupt>>) -> Result<Vec<KeyResult>, StateError> {
    checked
        .into_iter()
        .map(|r| r.map_err(Corrupt::into_error))
        .collect()
}

/// Applies `steps` to a value in memory (stores without a server of their own).
pub fn apply_steps(value: &mut Value, steps: &[Step]) -> Result<(), String> {
    for step in steps {
        match step {
            Step::Set(path, new) => path.set(value, new.clone()),
            Step::Increment(path, by) => path.increment(value, by),
            Step::IncrementFrom(path, by, start) => path.increment_from(value, by, start),
            Step::Remove(path) => path.remove(value),
        }?;
    }
    Ok(())
}

/// Whether `condition` holds for the live stored record.
#[must_use]
pub fn holds(condition: Option<Condition>, current: Option<&Record>) -> bool {
    match condition {
        None => true,
        Some(Condition::Exists) => current.is_some(),
        Some(Condition::NotExists) => current.is_none(),
        Some(Condition::VersionIs(version)) => current.is_some_and(|r| r.version == version),
    }
}

/// One attempt of an `update` as read and versioned write, for stores that
/// keep whole values: the new value and the condition that guards its
/// write, or `None` when `condition` does not hold for `current`.
pub fn planned_update(
    current: Option<&Record>,
    steps: &[Step],
    condition: Option<Condition>,
) -> Result<Option<(Value, Condition)>, StateError> {
    if !holds(condition, current) {
        return Ok(None);
    }
    let mut value = current.map_or(Value::Null, |r| r.value.clone());
    apply_steps(&mut value, steps).map_err(StateError::Invalid)?;
    let guard = current.map_or(Condition::NotExists, |r| Condition::VersionIs(r.version));
    Ok(Some((value, guard)))
}

/// Read-modify-write with optimistic concurrency, retried until `deadline`.
/// `merge` must depend only on the old value and the event, so a retry is safe.
pub async fn modify<F>(
    store: &dyn StateStore,
    key: &Value,
    stamp: Stamp,
    deadline: Instant,
    mut merge: F,
) -> Result<Value, StateError>
where
    F: FnMut(Option<&Value>) -> Result<Value, String> + Send,
{
    loop {
        let current = store.get(key, deadline).await?;
        let new = merge(current.as_ref().map(|r| &r.value)).map_err(StateError::Invalid)?;
        let condition = match &current {
            Some(record) => Condition::VersionIs(record.version),
            None => Condition::NotExists,
        };
        if store
            .put(key, &new, Some(condition), stamp, deadline)
            .await?
            == WriteOutcome::Applied
        {
            return Ok(new);
        }
        if Instant::now() >= deadline {
            return Err(StateError::Timeout);
        }
    }
}
