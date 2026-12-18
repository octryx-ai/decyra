//! Stored profiles that cannot be used: bytes that do not decode (the
//! store's checked reads give them as `Corrupt`, e.g. dynamodb in document
//! encoding; inside this module they become `{"$corrupt": {error, bytes}}`
//! and never leave it) or a value that does not merge (e.g. an older field
//! type). `profile_read` reads the first as `corrupt`; `profile_update`
//! fails on both or, with `onCorrupt: rebuild`, starts again from an empty
//! profile, after keeping the stored item in `quarantine` if one is set.

use std::sync::Arc;
use std::time::Instant;

use data_encoding::BASE64;
use decyra_sdk::{CompileCx, Eval, Record, Stamp, StateStore, Template};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::item::store_key;
use crate::update::Change;

/// The marker of a stored value that did not decode.
const CORRUPT: &str = "$corrupt";

/// A checked read as this module handles it: an item that does not decode
/// becomes a record holding the marker, with the item's version.
pub fn found(read: Result<Option<Record>, decyra_sdk::Corrupt>) -> Option<Record> {
    read.unwrap_or_else(|corrupt| Some(record(corrupt)))
}

/// The marker record of an item that does not decode.
pub fn record(corrupt: decyra_sdk::Corrupt) -> Record {
    let decyra_sdk::Corrupt {
        version,
        error,
        raw,
    } = corrupt;
    Record {
        value: json!({CORRUPT: {"error": error, "bytes": raw}}),
        version,
    }
}

/// The decode error of a stored value that did not decode, else `None`.
pub fn decode_error(value: &Value) -> Option<&str> {
    let map = value.as_object().filter(|map| map.len() == 1)?;
    map.get(CORRUPT)?.get("error")?.as_str()
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OnCorrupt {
    #[default]
    Fail,
    /// Start again from an empty profile; logged, counted in `rebuilt`.
    Rebuild,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct QuarantineConfig {
    /// Any datasource with state operations.
    datasource_ref: String,
    /// As the profile key, with `{profile}` and `{entity}`; e.g. with
    /// `${event.id}` each rebuild keeps its own item.
    key: Value,
}

/// Where a rebuild keeps the stored item first.
pub struct Quarantine {
    store: Arc<dyn StateStore>,
    key: Template,
}

impl Quarantine {
    pub fn compile(config: &QuarantineConfig, cx: &mut CompileCx<'_>) -> Result<Self, String> {
        let name = &config.datasource_ref;
        let store = (cx.connection(name)?.state.clone())
            .ok_or_else(|| format!("Datasource '{name}' does not offer state operations"))?;
        Ok(Self {
            store,
            key: cx.template(&config.key)?,
        })
    }

    /// The key pattern of this execution.
    pub fn pattern(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        ev.template(&self.key)
    }

    /// Writes what was stored under `key`: the bytes (base64) of a value
    /// that did not decode, else the value, with the version and error.
    pub async fn keep(
        &self,
        pattern: &Value,
        (change, key): (&Change, &Value),
        stored: &Record,
        error: &str,
        deadline: Instant,
    ) -> Result<(), String> {
        let (profile, entity) = (&change.profile, &change.entity);
        let mut item = json!({"profile": profile, "entity": entity, "key": key,
            "version": stored.version, "time": change.time, "error": error});
        match bytes(&stored.value) {
            Some(bytes) => item["raw"] = json!(BASE64.encode(&bytes)),
            None => item["value"] = stored.value.clone(),
        }
        let at = store_key(pattern, profile, entity);
        let kept = self.store.put(&at, &item, None, Stamp::default(), deadline);
        kept.await
            .map(|_| ())
            .map_err(|e| format!("quarantine of '{profile}': {e}"))
    }
}

/// The stored bytes of a value that did not decode.
fn bytes(value: &Value) -> Option<Vec<u8>> {
    decode_error(value)?;
    let list = value[CORRUPT]["bytes"].as_array()?;
    list.iter()
        .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
        .collect()
}
