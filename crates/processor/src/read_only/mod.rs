//! Datasources with `access: readOnly`: inputs another system writes. The
//! platform refuses every write through them — at load where a node is
//! known to write (`writers`), otherwise when the write is tried: the store
//! and publisher of the connection refuse it.

mod writers;

use std::sync::Arc;
use std::time::Instant;

use decyra_sdk::{
    Condition, Connection, Corrupt, Envelope, KeyResult, Publisher, Record, Stamp, StateError,
    StateStore, Step, StoreCapabilities, WriteOutcome, async_trait,
};
use serde_json::{Map, Value};

pub use writers::writers;

/// Fails when a node of `bundle` is known to write to a `readOnly` datasource.
pub(crate) fn check(bundle: &decyra_model::Bundle) -> anyhow::Result<()> {
    let problems = writers(bundle);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(anyhow::Error::msg(problems.join("; ")))
    }
}

/// `connection` of datasource `name`, refusing every write through its
/// store and publisher; reads go through unchanged.
#[must_use]
pub fn guard(name: &str, mut connection: Connection) -> Connection {
    let name: Arc<str> = Arc::from(name);
    if let Some(store) = connection.state.take() {
        let store = ReadOnlyStore {
            name: Arc::clone(&name),
            store,
        };
        connection.state = Some(Arc::new(store));
    }
    if let Some(publisher) = connection.publisher.take() {
        connection.publisher = Some(Arc::new(ReadOnlyPublisher { name, publisher }));
    }
    connection
}

fn refused(name: &str) -> StateError {
    StateError::Invalid(format!(
        "datasource '{name}' is readOnly: the platform does not write to it"
    ))
}

struct ReadOnlyStore {
    name: Arc<str>,
    store: Arc<dyn StateStore>,
}

#[async_trait]
impl StateStore for ReadOnlyStore {
    fn capabilities(&self) -> StoreCapabilities {
        self.store.capabilities()
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        self.store.get(key, deadline).await
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        self.store.batch_get(keys, deadline).await
    }

    async fn put(
        &self,
        _key: &Value,
        _value: &Value,
        _condition: Option<Condition>,
        _stamp: Stamp,
        _deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        Err(refused(&self.name))
    }

    async fn update(
        &self,
        _key: &Value,
        _steps: &[Step],
        _condition: Option<Condition>,
        _deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        Err(refused(&self.name))
    }

    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        self.store.get_checked(key, deadline).await
    }

    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        self.store.batch_get_checked(keys, deadline).await
    }

    async fn get_consistent(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        self.store.get_consistent(key, deadline).await
    }

    // `take` deletes, so a node needing it does not load.
    fn takes(&self) -> bool {
        false
    }

    async fn take(&self, _key: &Value, _deadline: Instant) -> Result<Option<Record>, StateError> {
        Err(refused(&self.name))
    }

    async fn update_returning(
        &self,
        _key: &Value,
        _steps: &[Step],
        _condition: Option<Condition>,
        _deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        Err(refused(&self.name))
    }

    // A lease is a write, so a trigger with `lockRef` here does not load.
    fn leases(&self) -> bool {
        false
    }

    async fn lease(
        &self,
        _key: &Value,
        _owner: &str,
        _expires_at: i64,
        _deadline: Instant,
    ) -> Result<bool, StateError> {
        Err(refused(&self.name))
    }

    async fn release(
        &self,
        _key: &Value,
        _owner: &str,
        _deadline: Instant,
    ) -> Result<bool, StateError> {
        Err(refused(&self.name))
    }
}

struct ReadOnlyPublisher {
    name: Arc<str>,
    publisher: Arc<dyn Publisher>,
}

#[async_trait]
impl Publisher for ReadOnlyPublisher {
    async fn publish(
        &self,
        _body: &Value,
        _params: &Map<String, Value>,
        _envelope: &Envelope,
        _deadline: Instant,
    ) -> Result<String, StateError> {
        Err(refused(&self.name))
    }

    fn buffered(&self) -> bool {
        self.publisher.buffered()
    }

    fn grouped(&self) -> bool {
        self.publisher.grouped()
    }
}
