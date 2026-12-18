//! The state store: one hash per key with `v` (the value, JSON or the
//! binary document format), `ver` (version), `upd` (optional) and, for a
//! lease, `own`; expiry via `EXPIREAT`. Reads with `HMGET` (pipelined for
//! batches, one round trip), writes with one Lua script each (`write`).

use std::time::Instant;

use decyra_sdk::{
    Condition, Corrupt, KeyResult, Record, Stamp, StateError, StateStore, Step, StoreCapabilities,
    WriteOutcome, async_trait, document,
};
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use redis::{Client, Script};
use serde_json::Value;

use crate::{RedisConfig, RedisEncoding, scripts};

/// One `HMGET key v ver`.
pub(crate) type Row = (Option<Vec<u8>>, Option<u64>);

pub(crate) struct Scripts {
    pub put: Script,
    pub take: Script,
    pub lease: Script,
    pub release: Script,
}

pub struct RedisStore {
    pub(crate) connection: crate::timed::Timed,
    prefix: String,
    encoding: RedisEncoding,
    pub(crate) scripts: Scripts,
    pub(crate) offer: Script,
}

impl RedisStore {
    pub async fn connect(config: &RedisConfig) -> Result<Self, String> {
        Self::connect_named(config, "").await
    }

    /// The same, its calls labelled with datasource `name`.
    pub async fn connect_named(config: &RedisConfig, name: &str) -> Result<Self, String> {
        let client = Client::open(config.url.as_str()).map_err(|e| e.to_string())?;
        let connection = if config.lazy_connect {
            ConnectionManager::new_lazy_with_config(client, ConnectionManagerConfig::new())
        } else {
            ConnectionManager::new(client).await
        }
        .map_err(|e| e.to_string())?;
        Ok(Self {
            connection: crate::timed::Timed::new(connection, name),
            prefix: config.key_prefix.clone(),
            encoding: config.encoding,
            scripts: Scripts {
                put: Script::new(scripts::PUT),
                take: Script::new(scripts::TAKE),
                lease: Script::new(scripts::LEASE),
                release: Script::new(scripts::RELEASE),
            },
            offer: Script::new(crate::cache::OFFER),
        })
    }

    /// `key` below the prefix.
    pub(crate) fn raw(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    pub(crate) fn key(&self, key: &Value) -> Result<String, StateError> {
        match key {
            Value::String(text) => Ok(format!("{}{text}", self.prefix)),
            Value::Number(n) => Ok(format!("{}{n}", self.prefix)),
            Value::Object(_) => Ok(format!("{}{key}", self.prefix)),
            other => Err(StateError::Invalid(format!(
                "key must be a string, number or object, got {other}"
            ))),
        }
    }

    /// The stored bytes of `value` in the configured encoding.
    pub(crate) fn encode(&self, value: &Value) -> Result<Vec<u8>, StateError> {
        match self.encoding {
            RedisEncoding::Json => Ok(value.to_string().into_bytes()),
            RedisEncoding::Zstd => document::encode(value).map_err(StateError::Invalid),
        }
    }

    /// `HMGET v ver` of every key in one pipeline.
    pub(crate) async fn rows(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Row>, StateError> {
        let mut pipe = redis::pipe();
        for key in keys {
            pipe.cmd("HMGET").arg(self.key(key)?).arg("v").arg("ver");
        }
        let mut connection = self.connection.clone();
        within(deadline, pipe.query_async(&mut connection)).await
    }
}

/// A stored value in either encoding (JSON never starts with the
/// format byte), so a datasource can switch without rewriting items.
pub(crate) fn record(
    value: Option<Vec<u8>>,
    version: Option<u64>,
) -> Result<Option<Record>, Corrupt> {
    let Some(raw) = value else { return Ok(None) };
    let version = version.unwrap_or(0);
    let decoded = if raw.first() == Some(&1) {
        document::decode(&raw)
    } else {
        serde_json::from_slice(&raw).map_err(|e| e.to_string())
    };
    match decoded {
        Ok(value) => Ok(Some(Record { value, version })),
        Err(error) => Err(Corrupt {
            version,
            error,
            raw,
        }),
    }
}

pub(crate) async fn within<T>(
    deadline: Instant,
    call: impl Future<Output = redis::RedisResult<T>>,
) -> Result<T, StateError> {
    tokio::time::timeout_at(deadline.into(), call)
        .await
        .map_err(|_| StateError::Timeout)?
        .map_err(|e| {
            if e.code() == Some("OOM") {
                StateError::Full(e.to_string())
            } else {
                StateError::Backend(e.to_string())
            }
        })
}

#[async_trait]
impl StateStore for RedisStore {
    fn capabilities(&self) -> StoreCapabilities {
        StoreCapabilities {
            partial_update: true,
            versioned: true,
            expiring: true,
        }
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        (self.get_checked(key, deadline).await?).map_err(Corrupt::into_error)
    }

    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        let mut connection = self.connection.clone();
        let fields = redis::cmd("HMGET")
            .arg(self.key(key)?)
            .arg("v")
            .arg("ver")
            .clone();
        let (value, version): Row = within(deadline, fields.query_async(&mut connection)).await?;
        Ok(record(value, version))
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
        let rows = self.rows(keys, deadline).await?;
        Ok(rows
            .into_iter()
            .map(|(value, version)| {
                let record = record(value, version)?;
                Ok(record.map_or(KeyResult::Missing, KeyResult::Found))
            })
            .collect())
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        self.write(key, value, condition, stamp, false, deadline)
            .await
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        Ok(
            match self.update_value(key, steps, condition, deadline).await? {
                Some(_) => WriteOutcome::Applied,
                None => WriteOutcome::ConditionFailed,
            },
        )
    }

    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        self.update_value(key, steps, condition, deadline).await
    }

    fn takes(&self) -> bool {
        true
    }

    async fn take(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        self.take_value(key, deadline).await
    }

    fn leases(&self) -> bool {
        true
    }

    async fn lease(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.lease_key(key, owner, expires_at, deadline).await
    }

    async fn release(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.release_key(key, owner, deadline).await
    }
}
