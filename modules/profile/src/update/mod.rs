//! `profile_update`: merges what an event contributes into stored profiles.
//! Changes: `[{profile, entity, time, fields}]`; changes of one profile are
//! merged first. Writes are conditional on the version and retried.
//! A change with an `eventId` is applied once per profile (`once.rs`).
//! `mode: replace` writes computed profiles (e.g. from a job) as a whole;
//! with `ifVersion` only over that stored version (compare and set).

use std::collections::HashMap;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Stamp, Template, async_trait, parse_config,
};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};

mod once;
mod write;

use crate::corrupt::{OnCorrupt, Quarantine, QuarantineConfig};
use crate::item::{Target, identity, store_key};
use crate::prefetch::First;
use crate::py;
use crate::schema::Schema;

pub struct UpdateType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct UpdateConfig {
    /// The store the profiles are in.
    datasource_ref: String,
    /// The profile schema file that describes the profiles.
    schema_ref: String,
    /// The store key, `{profile}` and `{entity}` filled in, e.g. `{profile}:{entity}`.
    key: Value,
    /// What the event contributes: `[{profile, entity, time, fields}]` (a template).
    changes: Value,
    /// Item lifetime after its `updated_at` (may be fractional); default the type's `expire`.
    ttl_seconds: Option<Value>,
    /// `merge` (into the stored profile by its version, the default) or `replace` (overwrite).
    #[serde(default)]
    mode: Mode,
    /// A stored profile that does not decode or cannot be merged (e.g.
    /// written by an older schema): `fail` the node (default) or `rebuild`
    /// it from this event.
    #[serde(default)]
    on_corrupt: OnCorrupt,
    /// With `rebuild`: keep the stored item here first (its bytes in
    /// base64 when it did not decode).
    quarantine: Option<QuarantineConfig>,
    /// At most this many profile writes at once (a job may change many).
    #[serde(default = "parallel")]
    parallel: usize,
    /// Merge writes of one profile before a lasting conflict fails the
    /// node (another writer keeps winning).
    #[serde(default = "max_attempts")]
    max_attempts: u32,
}

fn parallel() -> usize {
    16
}

fn max_attempts() -> u32 {
    8
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    /// Merge into the stored profile, conditional on its version.
    #[default]
    Merge,
    /// Overwrite with the given fields: unconditionally (last writer
    /// wins), or with a change's `ifVersion` only over that version.
    Replace,
}

struct Update {
    target: Target,
    changes: Template,
    ttl: Option<Template>,
    mode: Mode,
    on_corrupt: OnCorrupt,
    quarantine: Option<Quarantine>,
    parallel: usize,
    max_attempts: u32,
}

/// One profile's combined change.
pub(crate) struct Change {
    pub profile: String,
    pub entity: String,
    /// The changes without `eventId`, merged (`{}` when there is none).
    pub fields: Value,
    pub time: Value,
    /// Some change came without `eventId`.
    pub plain: bool,
    /// The changes with an `eventId`, in order.
    pub once: Vec<once::Once>,
    /// `mode: replace`: write only over this stored version (0: none stored).
    pub if_version: Option<u64>,
}

impl Change {
    fn new(profile: &str, entity: &str) -> Self {
        Self {
            profile: profile.into(),
            entity: entity.into(),
            fields: json!({}),
            time: Value::Null,
            plain: false,
            once: Vec::new(),
            if_version: None,
        }
    }

    /// In the format of `changes`.
    pub fn to_json(&self) -> Value {
        json!({"profile": self.profile, "entity": self.entity, "time": self.time, "fields": self.fields})
    }
}

impl NodeType for UpdateType {
    fn kind(&self) -> &'static str {
        "profile_update"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<UpdateConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: UpdateConfig = parse_config(config)?;
        let target = Target::compile(cx, &config.datasource_ref, &config.schema_ref, &config.key)?;
        if config.mode == Mode::Merge && !target.store.capabilities().versioned {
            return Err("profile_update needs a versioned datasource (versionField)".into());
        }
        if config.quarantine.is_some() && config.on_corrupt != OnCorrupt::Rebuild {
            return Err("quarantine: only used with onCorrupt: rebuild".into());
        }
        let ttl = (config.ttl_seconds.as_ref())
            .map(|t| cx.template(t))
            .transpose()?;
        let quarantine = (config.quarantine.as_ref())
            .map(|q| Quarantine::compile(q, cx))
            .transpose()?;
        Ok(Box::new(Update {
            target,
            changes: cx.template(&config.changes)?,
            ttl,
            mode: config.mode,
            on_corrupt: config.on_corrupt,
            quarantine,
            parallel: config.parallel.max(1),
            max_attempts: config.max_attempts.max(1),
        }))
    }
}

#[async_trait]
impl Node for Update {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let changes = combine(&self.target.schema, &ev.template(&self.changes)?, self.mode)?;
        let pattern = ev.template(&self.target.key)?;
        let ttl = match &self.ttl {
            Some(t) => Some(
                ev.template(t)?
                    .as_f64()
                    .ok_or("ttlSeconds must be a number")?,
            ),
            None => None,
        };
        let quarantine = (self.quarantine.as_ref())
            .map(|q| q.pattern(ev))
            .transpose()?;
        let at = Patterns {
            key: &pattern,
            quarantine: quarantine.as_ref(),
        };
        let deadline = ev.deadline;
        let keys: Vec<Value> = (changes.iter())
            .map(|c| store_key(at.key, &c.profile, &c.entity))
            .collect();
        let first = match self.mode {
            Mode::Merge => crate::prefetch::first_reads(&*self.target.store, &keys, deadline).await,
            Mode::Replace => vec![First::Read; keys.len()],
        };
        // Collected first: a lazy `map` held across `await` is not `Send`.
        let writes: Vec<_> = (changes.iter().zip(first))
            .map(|(change, read)| self.write(change, &at, ttl, deadline, read))
            .collect();
        let mut results = stream::iter(writes).buffer_unordered(self.parallel);
        let mut done = Vec::with_capacity(changes.len());
        while let Some(result) = results.next().await {
            done.push(result?);
        }
        Ok(summary(&done))
    }
}

/// `{written, rebuilt, skipped, conflicts: [{profile, entity}]}`.
fn summary(done: &[(&Change, write::Outcome)]) -> Value {
    let count = |f: fn(&write::Outcome) -> usize| done.iter().map(|(_, o)| f(o)).sum::<usize>();
    let conflicts: Vec<Value> = (done.iter())
        .filter(|(_, outcome)| outcome.conflict)
        .map(|(c, _)| json!({"profile": c.profile, "entity": c.entity}))
        .collect();
    json!({
        "written": count(|o| usize::from(o.written)),
        "rebuilt": count(|o| usize::from(o.rebuilt)),
        "skipped": count(|o| o.skipped),
        "conflicts": conflicts,
    })
}

/// The evaluated key patterns of one execution.
struct Patterns<'a> {
    key: &'a Value,
    quarantine: Option<&'a Value>,
}

/// `updated_at` = the change time in seconds (its type's `timeUnit`),
/// `expires_at` = that + ttl (the node's, else the type's `expire`), both
/// truncated.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn stamp(schema: &Schema, profile: &str, time: &Value, ttl: Option<f64>) -> Stamp {
    let options = schema.options(profile).ok();
    let per_second = options.map_or(1, |o| o.per_second);
    let t = time.as_f64().map(|t| t / per_second as f64);
    let ttl = ttl.or_else(|| options?.expire.map(|e| e as f64));
    Stamp {
        updated_at: t.map(|t| t.trunc() as i64),
        expires_at: t.zip(ttl).map(|(t, ttl)| (t + ttl).trunc() as i64),
    }
}

/// Groups changes per profile (merged, or the last one when replacing); the
/// latest time wins. Changes with an `eventId` stay apart until the write.
pub(crate) fn combine(schema: &Schema, changes: &Value, mode: Mode) -> Result<Vec<Change>, String> {
    let list = changes.as_array().ok_or("changes must be a list")?;
    let mut combined: Vec<Change> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    for change in list {
        let (profile, entity) = identity(change)?;
        let fields = change.get("fields").cloned().unwrap_or_else(|| json!({}));
        let time = change.get("time").cloned().unwrap_or(Value::Null);
        let (event_id, if_version) = options(change, mode)?;
        let key = (profile.to_owned(), entity.to_owned());
        let i = if let Some(&i) = index.get(&key) {
            i
        } else {
            // Unknown profile types fail here, before anything is written.
            schema.empty(profile)?;
            index.insert(key, combined.len());
            combined.push(Change::new(profile, entity));
            combined.len() - 1
        };
        let c = &mut combined[i];
        if let Some(id) = event_id {
            c.once.push(once::Once { id, fields, time });
            continue;
        }
        c.fields = match mode {
            Mode::Merge if c.plain => schema.merge(profile, &c.fields, &fields)?,
            _ => fields,
        };
        (c.time, c.plain, c.if_version) = (py::high(&c.time, &time), true, if_version);
    }
    Ok(combined)
}

/// A change's `eventId` (`mode: merge`, with a number `time`) and
/// `ifVersion` (`mode: replace`).
fn options(change: &Value, mode: Mode) -> Result<(Option<String>, Option<u64>), String> {
    let event_id = once::event_id(change)?;
    // An `ifVersion` that is null (e.g. from a read that found nothing)
    // means: only when none is stored.
    let if_version =
        match change.get("ifVersion") {
            None => None,
            Some(Value::Null) => Some(0),
            Some(v) => Some(v.as_u64().ok_or_else(|| {
                format!("ifVersion must be a whole number of at least 0, got {v}")
            })?),
        };
    match (mode, &event_id, if_version) {
        (Mode::Replace, Some(_), _) => Err("eventId: only with mode: merge".into()),
        (Mode::Merge, _, Some(_)) => Err("ifVersion: only with mode: replace".into()),
        (_, Some(_), _) if !change["time"].is_number() => Err(format!(
            "a change with eventId needs a number time, got {change}"
        )),
        _ => Ok((event_id, if_version)),
    }
}
