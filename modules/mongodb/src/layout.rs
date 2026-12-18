//! Where a key lives and how a value is stored: the collection (with
//! `{field}` placeholders from the key object), the `_id`, and the value as
//! BSON or as the binary document format (zstd, as `dynamodb` writes it).

use std::time::{SystemTime, UNIX_EPOCH};

use decyra_sdk::{Corrupt, Record, StateError, document};
use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{Binary, Bson, DateTime, Document, doc};
use serde_json::Value;

use crate::{MongoConfig, MongoEncoding};

pub(crate) struct Layout {
    collection: String,
    id_field: Option<String>,
    encoding: MongoEncoding,
}

impl Layout {
    pub fn new(config: &MongoConfig) -> Self {
        Self {
            collection: config.collection.clone(),
            id_field: config.id_field.clone(),
            encoding: config.encoding,
        }
    }

    /// Values stored as BSON (fields an update can reach), not as zstd.
    pub fn is_bson(&self) -> bool {
        self.encoding == MongoEncoding::Bson
    }

    /// The collection for `key`; placeholders come from the key object.
    pub fn collection(&self, key: &Value) -> Result<String, StateError> {
        if !decyra_sdk::has_placeholders(&self.collection) {
            return Ok(self.collection.clone());
        }
        let fields = key.as_object().ok_or_else(|| {
            StateError::Invalid("a collection with placeholders needs an object key".into())
        })?;
        decyra_sdk::fill_placeholders(&self.collection, fields).map_err(StateError::Invalid)
    }

    /// The `_id`: the `idField` of an object key, otherwise a text key as
    /// it is and any other key as JSON.
    pub fn id(&self, key: &Value) -> Result<String, StateError> {
        let key = match (&self.id_field, key) {
            (Some(field), Value::Object(fields)) => fields
                .get(field)
                .ok_or_else(|| StateError::Invalid(format!("key lacks the id field '{field}'")))?,
            _ => key,
        };
        match key {
            Value::String(text) => Ok(text.clone()),
            Value::Number(_) | Value::Object(_) => Ok(key.to_string()),
            other => Err(StateError::Invalid(format!(
                "key must be a string, number or object, got {other}"
            ))),
        }
    }

    pub fn encode(&self, value: &Value) -> Result<Bson, StateError> {
        match self.encoding {
            MongoEncoding::Bson => {
                mongodb::bson::to_bson(value).map_err(|e| StateError::Invalid(e.to_string()))
            }
            MongoEncoding::Zstd => Ok(Bson::Binary(Binary {
                subtype: BinarySubtype::Generic,
                bytes: document::encode(value).map_err(StateError::Invalid)?,
            })),
        }
    }

    /// A stored document as a record; a value that does not decode is
    /// `Corrupt` (never its content in the error).
    pub fn decode(document: &Document) -> Result<Record, Corrupt> {
        let version = document
            .get_i64("version")
            .ok()
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(0);
        let value = match document.get("value") {
            Some(Bson::Binary(binary)) => {
                document::decode(&binary.bytes).map_err(|error| Corrupt {
                    version,
                    error,
                    raw: binary.bytes.clone(),
                })?
            }
            Some(other) => other.clone().into_relaxed_extjson(),
            None => Value::Null,
        };
        Ok(Record { value, version })
    }
}

/// Matches documents that have not expired.
pub(crate) fn live() -> Document {
    let now = DateTime::from_millis(i64::try_from(now_ms()).unwrap_or(i64::MAX));
    doc! {"$or": [{"expires_at": {"$exists": false}}, {"expires_at": Bson::Null}, {"expires_at": {"$gt": now}}]}
}

pub(crate) fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}
