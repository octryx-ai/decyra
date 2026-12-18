//! Mapping between Decyra keys/values and `DynamoDB` items.
//! Attribute names only ever come from configuration.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_sdk_dynamodb::types::AttributeValue;
use decyra_sdk::{Corrupt, Record, Stamp, StateError};
use serde_json::Value;

use crate::config::{DocumentFormat, DynamoConfig, Encoding, KeyAttribute, KeyType};
use crate::document;

pub(crate) type Item = HashMap<String, AttributeValue>;

/// A stored item: decoded, or what makes it unusable.
pub(crate) type Decoded = Result<Option<Record>, Corrupt>;

pub(crate) struct Layout {
    table: String,
    partition: KeyAttribute,
    sort: Option<KeyAttribute>,
    pub version: Option<String>,
    expiry: Option<String>,
    updated: Option<String>,
    encoding: Encoding,
    /// The datasource's name (labels of its series).
    pub datasource: String,
}

impl Layout {
    pub fn new(spec: &DynamoConfig) -> Self {
        Self {
            table: spec.table.clone(),
            partition: spec.key.partition.clone(),
            sort: spec.key.sort.clone(),
            version: spec.version_field.clone(),
            expiry: spec.expiry_field.clone(),
            updated: spec.updated_field.clone(),
            encoding: spec.encoding.clone(),
            datasource: String::new(),
        }
    }

    /// The table for `key`: `{field}` placeholders come from the key object.
    pub fn table(&self, key: &Value) -> Result<String, StateError> {
        if !decyra_sdk::has_placeholders(&self.table) {
            return Ok(self.table.clone());
        }
        let fields = key.as_object().ok_or_else(|| {
            StateError::Invalid("a table with placeholders needs an object key".into())
        })?;
        decyra_sdk::fill_placeholders(&self.table, fields).map_err(StateError::Invalid)
    }

    pub fn partition_name(&self) -> &str {
        &self.partition.name
    }

    /// A scalar key names the partition; an object names every key attribute.
    pub fn key(&self, key: &Value) -> Result<Item, StateError> {
        let mut item = Item::new();
        match (key, &self.sort) {
            (Value::Object(fields), _) => {
                for attribute in std::iter::once(&self.partition).chain(&self.sort) {
                    let part = fields.get(&attribute.name).ok_or_else(|| {
                        StateError::Invalid(format!("key lacks attribute '{}'", attribute.name))
                    })?;
                    item.insert(attribute.name.clone(), scalar(part, attribute.ty)?);
                }
            }
            (scalar_key, None) => {
                item.insert(
                    self.partition.name.clone(),
                    scalar(scalar_key, self.partition.ty)?,
                );
            }
            (_, Some(_)) => {
                return Err(StateError::Invalid(
                    "table has a sort key; use an object key".into(),
                ));
            }
        }
        Ok(item)
    }

    /// Stable identity of an item or key item, from its key attributes.
    pub fn identity(&self, item: &Item) -> String {
        std::iter::once(&self.partition)
            .chain(&self.sort)
            .map(|attribute| match item.get(&attribute.name) {
                Some(AttributeValue::S(text) | AttributeValue::N(text)) => text.as_str(),
                _ => "",
            })
            .collect::<Vec<_>>()
            .join("\u{1f}")
    }

    /// `None` when the item has expired.
    /// The record, failing on a document that does not decode (plain reads).
    pub fn decode(&self, item: Item) -> Result<Option<Record>, StateError> {
        self.decode_checked(item)?.map_err(Corrupt::into_error)
    }

    /// The record, or the document that does not decode with its version
    /// and bytes (`get_checked`, `batch_get_checked`).
    pub fn decode_checked(&self, mut item: Item) -> Result<Decoded, StateError> {
        if self.expired(&item) {
            return Ok(Ok(None));
        }
        let version = self
            .version
            .as_ref()
            .and_then(|name| item.remove(name))
            .and_then(|v| v.as_n().ok().and_then(|n| n.parse().ok()))
            .unwrap_or(0);
        let value = match &self.encoding {
            Encoding::Native => {
                for name in self.reserved() {
                    item.remove(name);
                }
                serde_dynamo::from_item(item).map_err(|e| StateError::Backend(e.to_string()))?
            }
            Encoding::Document { attribute, .. } => {
                let corrupt = |error: String, raw: &[u8]| Corrupt {
                    version,
                    error,
                    raw: raw.to_vec(),
                };
                match item.get(attribute) {
                    Some(AttributeValue::S(json)) => match serde_json::from_str(json) {
                        Ok(value) => value,
                        Err(e) => return Ok(Err(corrupt(e.to_string(), json.as_bytes()))),
                    },
                    Some(AttributeValue::B(bytes)) => match document::decode(bytes.as_ref()) {
                        Ok(value) => value,
                        Err(e) => return Ok(Err(corrupt(e, bytes.as_ref()))),
                    },
                    _ => Value::Null,
                }
            }
        };
        Ok(Ok(Some(Record { value, version })))
    }

    pub fn encode(
        &self,
        key: &Value,
        value: &Value,
        version: u64,
        stamp: Stamp,
    ) -> Result<Item, StateError> {
        let mut item = match &self.encoding {
            Encoding::Native => {
                serde_dynamo::to_item(value).map_err(|e| StateError::Invalid(e.to_string()))?
            }
            Encoding::Document { .. } => Item::from_iter(self.document(value)?),
        };
        item.extend(self.key(key)?);
        if let Some(name) = &self.version {
            item.insert(name.clone(), AttributeValue::N(version.to_string()));
        }
        for (time, field, what) in [
            (stamp.updated_at, &self.updated, "updatedField"),
            (stamp.expires_at, &self.expiry, "expiryField"),
        ] {
            if let Some(time) = time {
                let name = field
                    .as_ref()
                    .ok_or_else(|| StateError::Invalid(format!("a timed write needs {what}")))?;
                item.insert(name.clone(), AttributeValue::N(time.to_string()));
            }
        }
        Ok(item)
    }

    /// The document attribute and the stored form of `value`; `None` in
    /// native encoding.
    pub fn document(&self, value: &Value) -> Result<Option<(String, AttributeValue)>, StateError> {
        let Encoding::Document { attribute, format } = &self.encoding else {
            return Ok(None);
        };
        let stored = match format {
            DocumentFormat::Json => AttributeValue::S(value.to_string()),
            DocumentFormat::Zstd => {
                AttributeValue::B(document::encode(value).map_err(StateError::Invalid)?.into())
            }
        };
        Ok(Some((attribute.clone(), stored)))
    }

    /// The attribute holding the expiry time, if items expire.
    pub fn expiry(&self) -> Option<&str> {
        self.expiry.as_deref()
    }

    pub fn is_native(&self) -> bool {
        matches!(self.encoding, Encoding::Native)
    }

    fn reserved(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.partition.name)
            .chain(self.sort.iter().map(|s| &s.name))
            .chain(&self.expiry)
            .chain(&self.updated)
    }

    pub(crate) fn expired(&self, item: &Item) -> bool {
        let Some(at) = self.expiry.as_ref().and_then(|name| item.get(name)) else {
            return false;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        at.as_n()
            .ok()
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|at| at <= now)
    }
}

fn scalar(value: &Value, ty: KeyType) -> Result<AttributeValue, StateError> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        other => {
            return Err(StateError::Invalid(format!(
                "key part must be a string or number, got {other}"
            )));
        }
    };
    Ok(match ty {
        KeyType::String => AttributeValue::S(text),
        KeyType::Number => AttributeValue::N(text),
    })
}
