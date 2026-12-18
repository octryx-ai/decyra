//! The overlay of `profile_read`: contributions held in the state store
//! (`profile_pending_add`) merged into the profiles read, exactly as the
//! later `profile_update` will merge them. One round trip for all keys,
//! beside the store read. A missing or slow store fails the read only
//! with `onError: fail`; otherwise every key says `overlay: unavailable`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_sdk::{CompileCx, Eval, Template};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::held::{HeldChanges, HeldEntries, holder};
use crate::item::store_key;
use crate::schema::Schema;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OverlayConfig {
    /// The datasource of `profile_pending_add`.
    datasource_ref: String,
    /// Its `key`: the held item of one profile, with `{profile}` and
    /// `{entity}`.
    key: Value,
    /// Budget of the read, within the node's deadline.
    timeout_ms: Option<u64>,
    /// The read failed or answered late: `ignore` (default) or `fail`.
    #[serde(default)]
    on_error: OnError,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum OnError {
    /// Read the profiles without the overlay (`overlay: unavailable`).
    #[default]
    Ignore,
    Fail,
}

pub struct Overlay {
    held: Arc<dyn HeldEntries>,
    key: Template,
    timeout: Option<Duration>,
    on_error: OnError,
}

/// What is held per key, or nothing when the store did not answer.
pub enum Held {
    Read(Vec<HeldChanges>),
    Unavailable,
}

impl Held {
    /// The held changes of key `i`, by pending id; `None`: unavailable.
    pub fn get(&self, i: usize) -> Option<&HeldChanges> {
        match self {
            Self::Read(all) => all.get(i),
            Self::Unavailable => None,
        }
    }
}

impl Overlay {
    pub fn compile(config: &OverlayConfig, cx: &mut CompileCx<'_>) -> Result<Self, String> {
        Ok(Self {
            held: holder(cx, &config.datasource_ref)?,
            key: cx.template(&config.key)?,
            timeout: config.timeout_ms.map(Duration::from_millis),
            on_error: config.on_error,
        })
    }

    /// The held items of the profiles `(profile, entity)`.
    pub fn keys(&self, ev: &mut Eval<'_>, ids: &[(&str, &str)]) -> Result<Vec<Value>, String> {
        let pattern = ev.template(&self.key)?;
        Ok(ids
            .iter()
            .map(|(profile, entity)| store_key(&pattern, profile, entity))
            .collect())
    }

    pub async fn fetch(&self, keys: &[Value], deadline: Instant) -> Result<Held, String> {
        let deadline = self
            .timeout
            .map_or(deadline, |t| deadline.min(Instant::now() + t));
        match self.held.read(keys, deadline).await {
            Ok(held) => Ok(Held::Read(held)),
            Err(error) if self.on_error == OnError::Ignore => {
                tracing::warn!(%error, "pending contributions unavailable; read without them");
                Ok(Held::Unavailable)
            }
            Err(error) => Err(format!("pending contributions: {error}")),
        }
    }

    /// One key's `(status, value)` with its held changes merged in, and the
    /// overlay status: `applied`, `none`, `unavailable`, or `skipped` when
    /// the stored value is unknown (`unresolved`, `corrupt`).
    pub fn apply(
        &self,
        schema: &Schema,
        profile: &str,
        (status, value): (&'static str, Value),
        held: Option<&HeldChanges>,
    ) -> Result<(&'static str, Value, &'static str), String> {
        let Some(held) = held else {
            return Ok((status, value, "unavailable"));
        };
        if matches!(status, "unresolved" | "corrupt") {
            return Ok((status, value, "skipped"));
        }
        if held.is_empty() {
            return Ok((status, value, "none"));
        }
        match merge(schema, profile, &value, held) {
            // As a read after the write: a profile only held is found.
            Ok(merged) => Ok(("found", merged, "applied")),
            Err(error) if self.on_error == OnError::Ignore => {
                tracing::warn!(profile, %error, "pending contributions not merged");
                Ok((status, value, "unavailable"))
            }
            Err(error) => Err(format!("pending contributions of '{profile}': {error}")),
        }
    }
}

/// The stored value with each held change merged in, in time order and
/// then by pending id, as a writer taking them one by one in that order
/// would; without a stored value the first change starts a new profile.
fn merge(
    schema: &Schema,
    profile: &str,
    stored: &Value,
    held: &HeldChanges,
) -> Result<Value, String> {
    let mut parts = Vec::with_capacity(held.len());
    for (id, change) in held {
        let time = change["time"].as_f64().unwrap_or(f64::NEG_INFINITY);
        parts.push((time, id, change));
    }
    parts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let mut value = (!stored.is_null()).then(|| stored.clone());
    let none = json!({});
    for (_, _, change) in &parts {
        let fields = change.get("fields").unwrap_or(&none);
        value = Some(schema.apply(profile, value.as_ref(), fields, &change["time"])?);
    }
    Ok(value.unwrap_or(Value::Null))
}
