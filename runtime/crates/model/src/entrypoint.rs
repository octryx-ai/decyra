//! Entrypoint: a trigger `type` handled by a module, the pipeline it runs,
//! and the module's config.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct EntrypointSpec {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "pipelineRef")]
    pub pipeline_ref: String,
    /// Dot path in the payload naming the tenant (becomes `meta.tenant`).
    #[serde(rename = "tenantField")]
    pub tenant_field: Option<String>,
    /// Pipelines that replace `pipelineRef` for one tenant.
    #[serde(rename = "tenantPipelines", default)]
    pub tenant_pipelines: BTreeMap<String, String>,
    /// HTTP: answer with a `Server-Timing` header (total, each node before
    /// the response, trace id). Off by default: it names internal nodes.
    #[serde(rename = "serverTiming", default)]
    pub server_timing: bool,
    /// HTTP: the answer when the pipeline fails or misses its deadline
    /// (instead of 500/504); the detail goes to log and trace.
    #[serde(rename = "fallbackResponse")]
    pub fallback_response: Option<FallbackResponse>,
    /// Instead of `fallbackResponse`: the one of another entrypoint.
    #[serde(rename = "fallbackRef")]
    pub fallback_ref: Option<String>,
    /// HTTP: successful answers carry no body (e.g. 202 for an accepted
    /// event); the status stays.
    #[serde(rename = "emptyBody", default)]
    pub empty_body: bool,
    /// What the payload must contain, for every trigger type.
    pub input: Option<InputContract>,
    /// Instead of `input`: the input contract of another entrypoint.
    #[serde(rename = "inputRef")]
    pub input_ref: Option<String>,
    /// HTTP: the status of every answer, whatever the pipeline's `respond`
    /// says (e.g. 202 for an accepted event).
    #[serde(rename = "respondStatus")]
    pub respond_status: Option<u16>,
    /// HTTP: a pool of its own for the part after `respond` — at most
    /// `workers` run at once, up to `queue` more wait; only a full queue
    /// sheds (fallback, else 503). Without it the global background limit.
    pub background: Option<BackgroundPool>,
    /// Instead of `background`: the pool of another entrypoint (shared).
    #[serde(rename = "backgroundRef")]
    pub background_ref: Option<String>,
    /// Pipelines chosen by a payload field, e.g. a message kind; others
    /// run `pipelineRef`. Applies after the tenant's pipeline choice.
    #[serde(rename = "routeBy")]
    pub route_by: Option<RouteBy>,
    /// Renames the payload's top-level keys before the schema, the input
    /// contract, `tenantField` and `routeBy` read them.
    pub names: Option<InputNames>,
    /// Constants added to the payload after `names`; they override.
    #[serde(default)]
    pub set: Map<String, Value>,
    /// Everything else; typed and validated by the module.
    #[serde(flatten)]
    pub config: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FallbackResponse {
    #[serde(default = "ok")]
    pub status: u16,
    /// A template over `event` and `meta` (what arrived, possibly `null`);
    /// of an object, each field is evaluated on its own (`null` when it
    /// fails). Without `body` (and `script`) the answer has none.
    pub body: Option<Value>,
    /// Instead of `body`: a Rhai script over `event` and `meta` that
    /// returns the whole body (`()` for none); it may import the bundle's
    /// scripts. An error or timeout answers `status` without body.
    pub script: Option<FallbackScript>,
    /// Also answer this way when the input is not JSON or breaks the
    /// input contract (instead of 400).
    #[serde(default)]
    pub on_invalid_input: bool,
}

/// The script of a fallback answer.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FallbackScript {
    /// Bundle-relative path of the `.rhai` file.
    pub file: String,
}

/// An entrypoint's own workers for the part after `respond`, with a
/// bounded wait queue in memory.
#[derive(Debug, Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackgroundPool {
    /// Background parts that run at once (at least 1).
    pub workers: u32,
    /// Background parts that may wait for a worker; beyond, a request is shed.
    #[serde(default)]
    pub queue: u32,
}

/// How the payload's top-level keys are renamed: `prefix` plus the key in
/// `case`. With `names` given, nested objects and arrays become compact
/// JSON text (with `flatten`, objects become keys of their own); scalars
/// stay.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InputNames {
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub case: NameCase,
    /// Keys (as they arrive) whose value is always text: objects, arrays,
    /// numbers and booleans as compact JSON text.
    #[serde(default)]
    pub keep_json: Vec<String>,
    /// Keys (as they arrive) removed from the payload.
    #[serde(default)]
    pub drop: Vec<String>,
    /// Nested objects become keys of their own, one per leaf: the parent's
    /// new name, `separator`, the child's key in `case` (`order.itemId` →
    /// `F_ORDER_ITEMID`). Arrays and `keepJson` keys stay JSON text.
    #[serde(default)]
    pub flatten: bool,
    /// What joins a parent's name and its child's key with `flatten`
    /// (default `_`; `.` gives the names of `VariableNameStrategy = DEFAULT`).
    #[serde(default = "underscore")]
    pub separator: String,
    /// Keys whose value is JSON `null` are removed (top level and, with
    /// `flatten`, every leaf; values in arrays and `keepJson` keys stay), so
    /// a `null` is a missing field, as a rule engine's JSON parser sees it.
    #[serde(default)]
    pub drop_null: bool,
}

fn underscore() -> String {
    "_".to_owned()
}

/// The case of a renamed key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NameCase {
    Upper,
    Lower,
    #[default]
    AsIs,
}

impl InputNames {
    /// The name `raw` gets.
    pub fn rename(&self, raw: &str) -> String {
        let mut name = String::with_capacity(self.prefix.len() + raw.len());
        name.push_str(&self.prefix);
        self.push_case(&mut name, raw);
        name
    }

    /// The name of a nested key under `parent` (a new name):
    /// `parent<separator>raw`.
    pub fn child(&self, parent: &str, raw: &str) -> String {
        let mut name = String::with_capacity(parent.len() + self.separator.len() + raw.len());
        name.push_str(parent);
        name.push_str(&self.separator);
        self.push_case(&mut name, raw);
        name
    }

    fn push_case(&self, name: &mut String, raw: &str) {
        match self.case {
            NameCase::Upper if raw.is_ascii() => {
                name.extend(raw.chars().map(|c| c.to_ascii_uppercase()));
            }
            NameCase::Lower if raw.is_ascii() => {
                name.extend(raw.chars().map(|c| c.to_ascii_lowercase()));
            }
            NameCase::Upper => name.push_str(&raw.to_uppercase()),
            NameCase::Lower => name.push_str(&raw.to_lowercase()),
            NameCase::AsIs => name.push_str(raw),
        }
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RouteBy {
    /// Dot path in the payload, e.g. `kind`.
    pub field: String,
    /// Field value → pipeline.
    pub pipelines: BTreeMap<String, String>,
}

fn ok() -> u16 {
    200
}

/// The input contract: payload fields by dot path with their business type
/// (a field type of a module, e.g. `ip`, `country`, `digits`).
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputContract {
    #[serde(default)]
    pub fields: BTreeMap<String, InputField>,
    /// Fields the contract does not name.
    #[serde(default)]
    pub unknown: Unknown,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InputField {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub on_invalid: OnInvalid,
    /// `false`: check the type but pass the value on as it came.
    #[serde(default = "yes")]
    pub normalize: bool,
    /// Passes the value on in another form of its type, e.g. `epochSeconds`
    /// or `epochMillis` for `datetime`; a value that does not convert is
    /// invalid (`onInvalid`).
    #[serde(default, rename = "as")]
    pub form: Option<String>,
    /// The type's own settings for this field (e.g. for `digits`: `strip`,
    /// `length`, `checksum`, `sensitive`, `mask`); a type that takes none
    /// refuses them.
    #[serde(default)]
    pub options: Option<serde_json::Value>,
}

fn yes() -> bool {
    true
}

/// What happens to a value that is not of its type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OnInvalid {
    /// The event is refused (HTTP 400, a queue message is not acknowledged).
    #[default]
    Reject,
    /// The value becomes `null`; a note goes to `meta.input.notes`.
    Empty,
    /// The value stays as it came; a note goes to `meta.input.notes`.
    Raw,
    /// The field is removed and the event continues; a note goes to
    /// `meta.input.notes`, and the drop is counted per entrypoint and field
    /// (`decyra_invalid_fields_total`, `invalidFields` in the report).
    Drop,
}

/// What happens to fields the contract does not name. Either way they are
/// counted with a guessed type (`/_decyra/unknown-fields`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Unknown {
    #[default]
    Keep,
    Drop,
    Reject,
}
