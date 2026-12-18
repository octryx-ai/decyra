//! Value encryption over any state store (`encryption` of a datasource):
//! every value is stored as `{"decyra_encrypted": {"keyId", "data"}}`, the
//! JSON of the value encrypted with the key named `keyId` (base64). Keys,
//! versions and expiry stay with the store as they are, so lookups, TTL and
//! conditions keep working. Leases go to the store unencrypted (they hold
//! an owner name only).

mod steps;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::{
    Condition, Corrupt, KeyResult, Record, Stamp, StateError, StateStore, Step, StoreCapabilities,
    WriteOutcome,
};
use crate::cipher::Cipher;

/// The one field of a stored encrypted value.
pub const FIELD: &str = "decyra_encrypted";

/// The keys of one datasource: the one new values get, the older ones.
#[derive(Debug)]
pub struct Encryption {
    key_id: String,
    keys: BTreeMap<String, Cipher>,
    accept_plain: bool,
}

impl Encryption {
    /// Encrypts with `current` (name, cipher), reads also with `old`.
    #[must_use]
    pub fn new(
        current: (String, Cipher),
        old: BTreeMap<String, Cipher>,
        accept_plain: bool,
    ) -> Self {
        let (key_id, cipher) = current;
        let mut keys = old;
        keys.insert(key_id.clone(), cipher);
        Self {
            key_id,
            keys,
            accept_plain,
        }
    }

    /// The stored form of `value`.
    ///
    /// # Errors
    /// When encryption fails (no randomness).
    pub fn seal(&self, value: &Value) -> Result<Value, StateError> {
        let plain = serde_json::to_vec(value).map_err(|e| StateError::Invalid(e.to_string()))?;
        let cipher = &self.keys[&self.key_id];
        let sealed = cipher.encrypt(&plain).map_err(StateError::Backend)?;
        Ok(json!({FIELD: {"keyId": self.key_id, "data": STANDARD.encode(sealed)}}))
    }

    /// The value of a stored form; a plain value is read as it is when
    /// `acceptPlain` allows. Errors name the key, never the content.
    ///
    /// # Errors
    /// When the key is unknown, the value does not decrypt or decode, or a
    /// plain value is not accepted.
    pub fn open(&self, stored: Value) -> Result<Value, StateError> {
        let Some(sealed) = sealed(&stored) else {
            if self.accept_plain {
                return Ok(stored);
            }
            return Err(failed("value is not encrypted (acceptPlain: false)"));
        };
        let key_id = sealed
            .get("keyId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let cipher = self.keys.get(key_id).ok_or_else(|| {
            failed(&format!(
                "value is encrypted with key '{key_id}', which is neither keyId nor in oldKeys"
            ))
        })?;
        let data = sealed
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let bytes = (STANDARD.decode(data))
            .map_err(|_| failed(&format!("value of key '{key_id}' is not base64")))?;
        let plain = (cipher.decrypt(&bytes))
            .map_err(|e| failed(&format!("value of key '{key_id}' {e}")))?;
        serde_json::from_slice(&plain).map_err(|_| {
            failed(&format!(
                "value of key '{key_id}' does not decrypt to JSON: wrong key or changed data"
            ))
        })
    }

    fn record(&self, record: Record) -> Result<Record, StateError> {
        Ok(Record {
            value: self.open(record.value)?,
            version: record.version,
        })
    }

    fn result(&self, result: KeyResult) -> Result<KeyResult, StateError> {
        match result {
            KeyResult::Found(record) => Ok(KeyResult::Found(self.record(record)?)),
            other => Ok(other),
        }
    }
}

/// The encrypted part of a stored value, if it is one.
fn sealed(stored: &Value) -> Option<&Value> {
    let object = stored.as_object().filter(|o| o.len() == 1)?;
    object.get(FIELD).filter(|v| v.is_object())
}

fn failed(problem: &str) -> StateError {
    StateError::Backend(format!("encryption: {problem}"))
}

/// A state store whose values are encrypted with `encryption`.
pub struct EncryptedStore {
    pub inner: Arc<dyn StateStore>,
    pub encryption: Arc<Encryption>,
}

#[async_trait::async_trait]
impl StateStore for EncryptedStore {
    /// As the store, but partial updates read and write the whole value
    /// under its version, so they need a versioned store.
    fn capabilities(&self) -> StoreCapabilities {
        let caps = self.inner.capabilities();
        StoreCapabilities {
            partial_update: caps.partial_update && caps.versioned,
            ..caps
        }
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        let read = self.inner.get(key, deadline).await?;
        read.map(|r| self.encryption.record(r)).transpose()
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        let read = self.inner.batch_get(keys, deadline).await?;
        read.into_iter()
            .map(|r| self.encryption.result(r))
            .collect()
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let sealed = self.encryption.seal(value)?;
        self.inner
            .put(key, &sealed, condition, stamp, deadline)
            .await
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let written = steps::apply(self, key, steps, condition, deadline).await?;
        Ok(match written {
            Some(_) => WriteOutcome::Applied,
            None => WriteOutcome::ConditionFailed,
        })
    }

    /// A value that does not decrypt fails the read, never `Corrupt`: a
    /// reader that rebuilds would overwrite what it could not read.
    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        match self.inner.get_checked(key, deadline).await? {
            Ok(read) => Ok(Ok(read.map(|r| self.encryption.record(r)).transpose()?)),
            Err(corrupt) => Ok(Err(corrupt)),
        }
    }

    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        let read = self.inner.batch_get_checked(keys, deadline).await?;
        (read.into_iter())
            .map(|r| match r {
                Ok(result) => self.encryption.result(result).map(Ok),
                Err(corrupt) => Ok(Err(corrupt)),
            })
            .collect()
    }

    async fn get_consistent(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        let read = self.inner.get_consistent(key, deadline).await?;
        read.map(|r| self.encryption.record(r)).transpose()
    }

    fn takes(&self) -> bool {
        self.inner.takes()
    }

    async fn take(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        let taken = self.inner.take(key, deadline).await?;
        taken.map(|r| self.encryption.record(r)).transpose()
    }

    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        if !self.capabilities().partial_update {
            return Err(StateError::Invalid(
                "an encrypted store returns the value of an update only when it keeps versions"
                    .into(),
            ));
        }
        steps::apply(self, key, steps, condition, deadline).await
    }

    fn leases(&self) -> bool {
        self.inner.leases()
    }

    async fn lease(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.inner.lease(key, owner, expires_at, deadline).await
    }

    async fn release(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.inner.release(key, owner, deadline).await
    }
}
