//! The stand-ins a simulation gives its nodes: state that reads through to
//! the real store (in a test run: only the suite's `liveStores`) and keeps
//! writes in memory, and publishers that only record what they would send
//! (`recorder.rs`).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use decyra_sdk::{
    Condition, Connection, Corrupt, KeyResult, Publisher, Record, Simulation, Stamp, StateError,
    StateStore, Step, StoreCapabilities, WriteOutcome, async_trait,
};
use serde_json::{Value, json};

use super::recorder::Recorder;

/// What a simulation recorded besides the node outputs.
#[derive(Default)]
pub(super) struct Journal {
    writes: Mutex<Vec<Value>>,
    pub(super) published: Mutex<Vec<Value>>,
    /// What the simulation wrote (`None`: took), by datasource and key;
    /// reads see it.
    overlay: Mutex<HashMap<String, HashMap<String, Option<Record>>>>,
    /// A test run: reads of a key the run did not write go to the real
    /// store only for these datasources; `None` (a simulation): for all.
    isolated: Mutex<Option<BTreeSet<String>>>,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Journal {
    /// Forgets everything: the next simulation starts as the first.
    pub(super) fn reset(&self) {
        locked(&self.writes).clear();
        locked(&self.published).clear();
        locked(&self.overlay).clear();
    }

    /// From now on, untouched keys read as missing except in `live`.
    pub(super) fn isolate(&self, live: &[String]) {
        *locked(&self.isolated) = Some(live.iter().cloned().collect());
    }

    fn reads_through(&self, name: &str) -> bool {
        locked(&self.isolated)
            .as_ref()
            .is_none_or(|live| live.contains(name))
    }

    /// The writes and publishes since the last call.
    pub(super) fn take(&self) -> (Vec<Value>, Vec<Value>) {
        let take = |list: &Mutex<Vec<Value>>| {
            std::mem::take(
                &mut *list
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
        };
        (take(&self.writes), take(&self.published))
    }
}

pub(super) fn wrap(name: &str, connection: &Connection, journal: &Arc<Journal>) -> Connection {
    let state = connection.state.clone().map(|real| {
        let shadow = Shadow {
            name: name.to_owned(),
            real,
            journal: journal.clone(),
        };
        Arc::new(shadow) as Arc<dyn StateStore>
    });
    let publisher = connection.publisher.as_ref().map(|real| {
        Arc::new(Recorder {
            name: name.to_owned(),
            grouped: real.grouped(),
            journal: journal.clone(),
        }) as Arc<dyn Publisher>
    });
    // Read-only sources such as rule sets; nodes that could act through a
    // handle are not simulatable and refused, or use `state` (`Simulation`).
    let mut native = connection.native.clone();
    native.push(Arc::new(Simulation));
    Connection {
        state,
        publisher,
        // Copies would outlive the simulation: reads go to the store.
        cache: None,
        native,
        generations: connection.generations.clone(),
    }
}

/// Reads through to the real store, keeps writes in memory.
struct Shadow {
    name: String,
    real: Arc<dyn StateStore>,
    journal: Arc<Journal>,
}

impl Shadow {
    /// What the simulation left at `key`: `Missing` after a take; `None`
    /// when it did not touch the key.
    fn written(&self, key: &Value) -> Option<KeyResult> {
        let overlay = locked(&self.journal.overlay);
        let record = overlay.get(&self.name)?.get(&key.to_string())?.clone();
        Some(record.map_or(KeyResult::Missing, KeyResult::Found))
    }

    fn through(&self) -> bool {
        self.journal.reads_through(&self.name)
    }

    fn keep(&self, key: &Value, record: Record) {
        let entry = json!({"datasource": self.name, "key": key, "value": record.value});
        self.note(key, entry, Some(record));
    }

    /// A take: later reads find nothing.
    fn drop_value(&self, key: &Value) {
        let entry = json!({"datasource": self.name, "key": key, "value": null, "taken": true});
        self.note(key, entry, None);
    }

    fn note(&self, key: &Value, entry: Value, record: Option<Record>) {
        locked(&self.journal.writes).push(entry);
        locked(&self.journal.overlay)
            .entry(self.name.clone())
            .or_default()
            .insert(key.to_string(), record);
    }
}

fn holds(condition: Option<Condition>, current: Option<&Record>) -> bool {
    match condition {
        None => true,
        Some(Condition::Exists) => current.is_some(),
        Some(Condition::NotExists) => current.is_none(),
        Some(Condition::VersionIs(v)) => current.is_some_and(|r| r.version == v),
    }
}

#[async_trait]
impl StateStore for Shadow {
    fn capabilities(&self) -> StoreCapabilities {
        self.real.capabilities()
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        match self.written(key) {
            Some(KeyResult::Found(record)) => Ok(Some(record)),
            None if self.through() => self.real.get(key, deadline).await,
            Some(_) | None => Ok(None),
        }
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        decyra_sdk::strict(self.batch_get_checked(keys, deadline).await?)
    }

    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        let mut results = if self.through() {
            self.real.batch_get_checked(keys, deadline).await?
        } else {
            keys.iter().map(|_| Ok(KeyResult::Missing)).collect()
        };
        for (key, result) in keys.iter().zip(results.iter_mut()) {
            if let Some(written) = self.written(key) {
                *result = Ok(written);
            }
        }
        Ok(results)
    }

    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        match self.written(key) {
            Some(KeyResult::Found(record)) => Ok(Ok(Some(record))),
            None if self.through() => self.real.get_checked(key, deadline).await,
            Some(_) | None => Ok(Ok(None)),
        }
    }

    fn takes(&self) -> bool {
        self.real.takes()
    }

    /// Reads through, deletes only in the overlay.
    async fn take(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        let current = self.get(key, deadline).await?;
        if current.is_some() {
            self.drop_value(key);
        }
        Ok(current)
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        c: Option<Condition>,
        _stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let current = self.get(key, deadline).await?;
        if !holds(c, current.as_ref()) {
            return Ok(WriteOutcome::ConditionFailed);
        }
        let version = current.map_or(0, |r| r.version) + 1;
        self.keep(
            key,
            Record {
                value: value.clone(),
                version,
            },
        );
        Ok(WriteOutcome::Applied)
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        c: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        Ok(
            match self.update_returning(key, steps, c, deadline).await? {
                Some(_) => WriteOutcome::Applied,
                None => WriteOutcome::ConditionFailed,
            },
        )
    }

    /// One simulated event at a time: nothing writes between read and keep.
    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        c: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        let current = self.get(key, deadline).await?;
        if !holds(c, current.as_ref()) {
            return Ok(None);
        }
        let version = current.as_ref().map_or(0, |r| r.version) + 1;
        let mut value = current.map_or(Value::Null, |r| r.value);
        decyra_sdk::apply_steps(&mut value, steps).map_err(StateError::Invalid)?;
        self.keep(
            key,
            Record {
                value: value.clone(),
                version,
            },
        );
        Ok(Some(value))
    }
}
