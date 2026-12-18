//! `profile_pending_add` and `profile_pending_take`: contributions held in
//! the state store until they are written, e.g. until a later event or at
//! the latest at a due time. Add combines the changes per profile as
//! `profile_update` does and holds each profile's change under the
//! profile's key, which the overlay of `profile_read` merges in; take
//! removes entries and puts out their changes for `profile_update`.
//! Layouts: `held/`.

use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use decyra_module_redis::DUE;
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::held::{HeldEntries, Hold, Pick, Taken, holder};
use crate::item::store_key;
use crate::schema::Schema;
use crate::update::{Mode, combine};

pub struct AddType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AddConfig {
    /// The state datasource that holds the entries (on redis in its own
    /// layout).
    datasource_ref: String,
    /// The profile schema file that describes the profiles.
    schema_ref: String,
    /// The held item of one profile with `{profile}` and `{entity}`, e.g.
    /// `"pending:${meta.tenant}:{profile}:{entity}"`; the overlay's `key`.
    /// Text on redis; on other stores also a key object.
    key: Value,
    /// The entry's id, e.g. the request id; adding it again replaces it.
    pending: Value,
    /// When a sweep takes the entry (take with `due`), epoch seconds.
    due: Value,
    /// The due set of the entries, e.g. `pending:due:${meta.tenant}` so
    /// that a sweep takes one tenant's entries; default `pending:due`.
    due_set: Option<String>,
    /// `[{profile, entity, time, fields}]` as for `profile_update`.
    changes: Value,
    /// Kept with the entry and put out by take; any JSON.
    data: Option<Value>,
    /// Lifetime of the entry and its hashes, renewed by every add; longer
    /// than until `due`, so that a sweep takes the entry first. Default the
    /// longest `expire` of the entry's profile types.
    ttl_seconds: Option<NonZeroU64>,
}

struct Add {
    held: Arc<dyn HeldEntries>,
    schema: Arc<Schema>,
    key: Template,
    pending: Template,
    due: Template,
    due_set: Template,
    changes: Template,
    data: Option<Template>,
    ttl: Option<NonZeroU64>,
}

impl NodeType for AddType {
    fn kind(&self) -> &'static str {
        "profile_pending_add"
    }

    /// Acts only through the datasource's state store (`held::holder`).
    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<AddConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![
            Variable::new("pending", "text"),
            Variable::new("profiles", "integer"),
        ]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: AddConfig = parse_config(config)?;
        let data = config.data.as_ref().map(|d| cx.template(d)).transpose()?;
        let schema = Schema::of_file(&config.schema_ref, cx.file(&config.schema_ref)?)?;
        schema.held_ttl_known(config.ttl_seconds.is_some())?;
        Ok(Box::new(Add {
            held: holder(cx, &config.datasource_ref)?,
            schema: Arc::new(schema),
            key: cx.template(&config.key)?,
            pending: cx.template(&config.pending)?,
            due: cx.template(&config.due)?,
            due_set: due_set(cx, config.due_set)?,
            changes: cx.template(&config.changes)?,
            data,
            ttl: config.ttl_seconds,
        }))
    }
}

#[async_trait]
impl Node for Add {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let id = id(&ev.template(&self.pending)?)?;
        let due = number(&ev.template(&self.due)?, "due")?;
        let due_set = text(&ev.template(&self.due_set)?, "dueSet")?;
        let pattern = ev.template(&self.key)?;
        let changes = combine(&self.schema, &ev.template(&self.changes)?, Mode::Merge)?;
        // Held changes are kept per pending id, which a redelivery repeats.
        if changes.iter().any(|c| !c.once.is_empty()) {
            return Err(
                "eventId: only for profile_update; the pending id dedupes held changes".into(),
            );
        }
        let data = self.data.as_ref().map(|d| ev.template(d)).transpose()?;
        let parts: Vec<(Value, Value)> = (changes.iter())
            .map(|c| (store_key(&pattern, &c.profile, &c.entity), c.to_json()))
            .collect();
        let all = Value::Array(parts.iter().map(|(_, change)| change.clone()).collect());
        let ttl = (self.schema).held_ttl(self.ttl, changes.iter().map(|c| c.profile.as_str()))?;
        let add = Hold {
            id: &id,
            due,
            due_set: &due_set,
            ttl,
            parts: &parts,
            changes: &all,
            data: data.as_ref(),
        };
        let held = self.held.hold(&add, ev.deadline).await;
        held.map_err(|e| e.to_string())?;
        Ok(json!({"pending": id, "profiles": parts.len()}))
    }
}

pub struct TakeType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TakeConfig {
    /// The datasource of the add.
    datasource_ref: String,
    /// The id of an entry or a list of ids, e.g. at a later event.
    pending: Option<Value>,
    /// Instead of ids: the due entries, earliest first (a sweep).
    due: Option<DueConfig>,
    /// With `due`: the add's `dueSet`; default `pending:due`. Entries taken
    /// by id leave the due set they were added to.
    due_set: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DueConfig {
    /// Entries due by this time, epoch seconds; default now.
    now: Option<Value>,
    /// At most this many entries; default 100.
    limit: Option<NonZeroU32>,
}

const DEFAULT_LIMIT: NonZeroU32 = NonZeroU32::new(100).unwrap();

enum Select {
    Ids(Template),
    Due {
        set: Template,
        now: Option<Template>,
        limit: NonZeroU32,
    },
}

struct Take {
    held: Arc<dyn HeldEntries>,
    select: Select,
}

impl NodeType for TakeType {
    fn kind(&self) -> &'static str {
        "profile_pending_take"
    }

    /// Acts only through the datasource's state store (`held::holder`).
    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<TakeConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![
            Variable::new("taken", "list"),
            Variable::new("changes", "list"),
        ]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: TakeConfig = parse_config(config)?;
        let select = match (&config.pending, &config.due) {
            (Some(_), _) if config.due_set.is_some() => {
                return Err("dueSet: only used with due".into());
            }
            (Some(ids), None) => Select::Ids(cx.template(ids)?),
            (None, Some(due)) => Select::Due {
                set: due_set(cx, config.due_set)?,
                now: due.now.as_ref().map(|now| cx.template(now)).transpose()?,
                limit: due.limit.unwrap_or(DEFAULT_LIMIT),
            },
            _ => return Err("give either pending or due".into()),
        };
        Ok(Box::new(Take {
            held: holder(cx, &config.datasource_ref)?,
            select,
        }))
    }
}

/// Puts out `{taken: [{pending, changes, data}], changes}` (all, for `profile_update`).
#[async_trait]
impl Node for Take {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let taken = match &self.select {
            Select::Ids(ids) => {
                let ids = match ev.template(ids)? {
                    Value::Array(list) => list.iter().map(id).collect::<Result<Vec<_>, _>>()?,
                    one => vec![id(&one)?],
                };
                self.held.take(&Pick::Ids(&ids), ev.deadline).await
            }
            Select::Due { set, now, limit } => {
                let set = text(&ev.template(set)?, "dueSet")?;
                let at = match now {
                    Some(now) => number(&ev.template(now)?, "now")?,
                    None => epoch_seconds(),
                };
                let pick = Pick::DueBy {
                    set: &set,
                    at,
                    limit: limit.get(),
                };
                self.held.take(&pick, ev.deadline).await
            }
        };
        Ok(output(taken.map_err(|e| e.to_string())?))
    }
}

fn output(taken: Vec<Taken>) -> Value {
    let mut entries = Vec::with_capacity(taken.len());
    let mut all = Vec::new();
    for Taken { id, changes, data } in taken {
        if let Value::Array(list) = &changes {
            all.extend(list.iter().cloned());
        }
        entries.push(json!({"pending": id, "changes": changes, "data": data}));
    }
    json!({"taken": entries, "changes": all})
}

/// A pending id: text, or a number written as text.
fn id(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(n) => Ok(n.to_string()),
        other => Err(format!("pending must be text or a number, got {other}")),
    }
}

/// The due set's template; default `pending:due`.
fn due_set(cx: &mut CompileCx<'_>, set: Option<String>) -> Result<Template, String> {
    cx.template(&Value::String(set.unwrap_or_else(|| DUE.to_owned())))
}

fn text(value: &Value, setting: &str) -> Result<String, String> {
    match value {
        Value::String(text) if !text.is_empty() => Ok(text.clone()),
        other => Err(format!("{setting} must be text, got {other}")),
    }
}

fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

fn number(value: &Value, setting: &str) -> Result<f64, String> {
    value
        .as_f64()
        .ok_or_else(|| format!("{setting} must be a number, got {value}"))
}
