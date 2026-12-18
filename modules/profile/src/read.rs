//! `profile_read`: reads profiles in one batch. Keys: `[{profile, entity}]`;
//! the output has one entry per key, in order, with `status` found, missing,
//! unresolved (not read in time; never the same as missing) or corrupt
//! (stored, but does not decode; with `error`), `value` with every active
//! field and `fields` with their states (`view.rs`), and the stored
//! `version` when stored (left out otherwise) for `ifVersion` of
//! `profile_update`. With an
//! `overlay`, held contributions are merged in (`overlay.rs`).

use decyra_sdk::{
    CompileCx, Config, Eval, KeyResult, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use futures_util::future::join;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::corrupt::decode_error;
use crate::item::{Target, identity, store_key};
use crate::overlay::{Held, Overlay, OverlayConfig};
use crate::schema::Schema;

pub struct ReadType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReadConfig {
    /// The store the profiles are in.
    datasource_ref: String,
    /// The profile schema file that describes the profiles.
    schema_ref: String,
    /// The store key of a profile, with `{profile}` and `{entity}` filled in, e.g.
    /// `{profile}:{entity}`.
    key: Value,
    /// The profiles to read, `[{profile, entity}]` (a template), in one batch; the output has one
    /// entry per key, in order.
    keys: Value,
    /// `raw` (stored values) or `read` (derived views, e.g. counts).
    #[serde(default)]
    view: View,
    /// Merge contributions held in Redis (`profile_pending_add`) into the
    /// profiles; every key then also says `overlay`.
    overlay: Option<OverlayConfig>,
    /// The time that decides which fields with `expire` have expired, in
    /// the type's time unit, e.g. `${event.t}`; default the clock.
    now: Option<Value>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum View {
    #[default]
    Raw,
    Read,
}

struct Read {
    target: Target,
    keys: Template,
    view: View,
    overlay: Option<Overlay>,
    now: Option<Template>,
}

impl NodeType for ReadType {
    fn kind(&self) -> &'static str {
        "profile_read"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<ReadConfig>()
    }

    fn outputs(&self, config: &Config, cx: &OutputsCx<'_>) -> Vec<Variable> {
        let Ok(config) = parse_config::<ReadConfig>(config) else {
            return Vec::new();
        };
        let schema = cx
            .file(&config.schema_ref)
            .and_then(|t| Schema::of_file(&config.schema_ref, t).ok());
        let (view, overlay) = (config.view == View::Read, config.overlay.is_some());
        schema.map_or_else(Vec::new, |s| {
            crate::outputs::read(&s, &config.keys, view, overlay)
        })
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ReadConfig = parse_config(config)?;
        let overlay = config
            .overlay
            .as_ref()
            .map(|overlay| Overlay::compile(overlay, cx))
            .transpose()?;
        Ok(Box::new(Read {
            target: Target::compile(cx, &config.datasource_ref, &config.schema_ref, &config.key)?,
            keys: cx.template(&config.keys)?,
            view: config.view,
            overlay,
            now: config.now.as_ref().map(|n| cx.template(n)).transpose()?,
        }))
    }
}

#[async_trait]
impl Node for Read {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let wanted = ev.template(&self.keys)?;
        let wanted = wanted.as_array().ok_or("keys must be a list")?;
        let ids = wanted.iter().map(identity).collect::<Result<Vec<_>, _>>()?;
        let pattern = ev.template(&self.target.key)?;
        let now = match &self.now {
            Some(now) => Some(ev.template(now)?.as_f64().ok_or("now must be a number")?),
            None => None,
        };
        let store_keys: Vec<Value> = ids
            .iter()
            .map(|(profile, entity)| store_key(&pattern, profile, entity))
            .collect();
        let read = self
            .target
            .store
            .batch_get_checked(&store_keys, ev.deadline);
        // Store and overlay are read at the same time.
        let (results, held) = match &self.overlay {
            Some(overlay) => {
                let keys = overlay.keys(ev, &ids)?;
                let (results, held) = join(read, overlay.fetch(&keys, ev.deadline)).await;
                (results, Some(held?))
            }
            None => (read.await, None),
        };
        let results = results.map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(results.len());
        let results = results.into_iter().map(|r| match r {
            Ok(result) => result,
            Err(corrupt) => KeyResult::Found(crate::corrupt::record(corrupt)),
        });
        for (i, ((profile, entity), result)) in ids.iter().zip(results).enumerate() {
            let held = held.as_ref().map(|held| (held, i));
            out.push(self.entry((profile, entity), result, held, now)?);
        }
        Ok(Value::Array(out))
    }
}

impl Read {
    /// The output of one key; `held` (all keys, this key's index) is set
    /// when there is an overlay.
    fn entry(
        &self,
        (profile, entity): (&str, &str),
        result: KeyResult,
        held: Option<(&Held, usize)>,
        now: Option<f64>,
    ) -> Result<Value, String> {
        let schema = &self.target.schema;
        let (error, version) = match &result {
            KeyResult::Found(record) => (
                decode_error(&record.value).map(str::to_owned),
                Some(record.version),
            ),
            _ => (None, None),
        };
        let stored = match result {
            KeyResult::Found(_) if error.is_some() => ("corrupt", Value::Null),
            KeyResult::Found(record) => ("found", record.value),
            KeyResult::Missing => ("missing", Value::Null),
            KeyResult::Unresolved(_) => ("unresolved", Value::Null),
        };
        let (status, value, overlay) = match (&self.overlay, held) {
            (Some(overlay), Some((held, i))) => {
                let (status, value, applied) =
                    overlay.apply(schema, profile, stored, held.get(i))?;
                (status, value, Some(applied))
            }
            _ => (stored.0, stored.1, None),
        };
        let mut entry =
            json!({"profile": profile, "entity": entity, "status": status, "value": null});
        if let Some(version) = version {
            entry["version"] = json!(version);
        }
        match status {
            "found" => {
                let read = schema.view_at(profile, value, self.view == View::Read, now)?;
                (entry["value"], entry["fields"]) = read;
            }
            "missing" => entry["fields"] = schema.absent(profile)?,
            // The decoder's message only, never the stored bytes.
            "corrupt" => entry["error"] = json!(error),
            _ => {}
        }
        if let Some(overlay) = overlay {
            entry["overlay"] = json!(overlay);
        }
        Ok(entry)
    }
}
