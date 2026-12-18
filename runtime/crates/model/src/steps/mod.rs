//! Steps: the pipeline form of the configuration model. A step calls one
//! block on named values: `- lookup: {name: country, key: event.country}`.
//! Which keys are inputs and which are parameters says the block's
//! contract (`crate::contract`), checked by the engine; here steps are
//! parsed and lowered to nodes, so every tool keeps seeing one form.

mod check;
mod formula;
mod layout;
mod lower;
pub mod rewrite;
mod typed;

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::{Map, Value};

use crate::pipeline::OnError;

pub use check::check;
/// The steps a formula text reads (a formula step's `formula` and `set`).
pub use formula::names as formula_reads;
pub use layout::{Binding, Slot, StepLayout};
pub(crate) use lower::lower;
pub use lower::{lower_steps, version_fits};

/// Value roots that are not steps; `failures.<step>` is `{message,
/// status}` of a step that failed and was recovered (`onError`), else null.
pub const ROOTS: [&str; 3] = ["event", "meta", "failures"];
/// The roots a step input may be bound to (`failures` is read in templates).
pub const INPUT_ROOTS: [&str; 2] = ["event", "meta"];
/// Names a step may not take: the roots and what scripts see.
pub const RESERVED: [&str; 7] = [
    "event", "meta", "failures", "nodes", "timings", "item", "index",
];

/// One block call.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The block, possibly with a version: `zone`, `zone@1`, `zone@1.2.0`.
    pub block: String,
    /// The value it produces; defaults to the block name.
    pub name: Option<String>,
    /// Condition; when false the step's value is `null`.
    pub when: Option<String>,
    pub timeout_ms: Option<u64>,
    pub on_error: Option<OnError>,
    pub part: Option<String>,
    /// Earlier steps this one waits for besides those whose values it
    /// reads; with it a `rhai` or `respond` step waits only for these and
    /// the values it reads, not for every earlier step.
    pub after: Vec<String>,
    /// Where the step was written when a compiler produced it, e.g.
    /// `library/pay.yaml:12:9 score/tokens@1`; shown in traces.
    pub authored_at: Option<String>,
    /// Inputs (value references) and parameters, by the contract's names.
    pub args: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StepDefaults {
    pub timeout_ms: Option<u64>,
    pub on_error: Option<OnError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    name: Option<String>,
    #[serde(rename = "if")]
    when: Option<String>,
    timeout_ms: Option<u64>,
    on_error: Option<OnError>,
    part: Option<String>,
    #[serde(default)]
    after: Vec<String>,
    authored_at: Option<String>,
    /// Arguments passed as they are, also those named like a step setting
    /// (`with: {name: …}` gives the block a parameter `name`).
    #[serde(default)]
    with: Map<String, Value>,
    #[serde(flatten)]
    args: Map<String, Value>,
}

impl Step {
    /// The name of the value: `name`, else the block without version.
    pub fn value_name(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| self.block_name())
    }

    /// The block without version.
    pub fn block_name(&self) -> &str {
        self.block.split('@').next().unwrap_or_default()
    }

    /// The version after `@`, if any.
    pub fn version(&self) -> Option<&str> {
        self.block.split_once('@').map(|(_, v)| v)
    }
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let calls = BTreeMap::<String, Option<Body>>::deserialize(deserializer)?;
        if calls.len() != 1 {
            let keys: Vec<&str> = calls.keys().map(String::as_str).collect();
            return Err(D::Error::custom(format!(
                "expected one block call like `lookup: {{…}}`, found keys [{}]",
                keys.join(", ")
            )));
        }
        let (block, body) = calls.into_iter().next().expect("one entry");
        let mut body = body.unwrap_or(Body {
            name: None,
            when: None,
            timeout_ms: None,
            on_error: None,
            part: None,
            after: Vec::new(),
            authored_at: None,
            with: Map::new(),
            args: Map::new(),
        });
        for (key, value) in std::mem::take(&mut body.with) {
            if body.args.insert(key.clone(), value).is_some() {
                let message =
                    format!("{block}: argument '{key}' is set both in `with` and beside it");
                return Err(D::Error::custom(message));
            }
        }
        Ok(Self {
            block,
            name: body.name,
            when: body.when,
            timeout_ms: body.timeout_ms,
            on_error: body.on_error,
            part: body.part,
            after: body.after,
            authored_at: body.authored_at,
            args: body.args,
        })
    }
}

impl JsonSchema for Step {
    fn schema_name() -> Cow<'static, str> {
        "Step".into()
    }

    /// Any one block call; `crate::schema` replaces it with one schema per
    /// registered block.
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "object",
            "minProperties": 1,
            "maxProperties": 1,
            "additionalProperties": {"type": ["object", "null"]}
        })
    }
}

/// True for a value or node name: `[a-z][a-z0-9_]*`.
pub fn is_value_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The root and the path of a value reference: `country.code` →
/// (`country`, [`code`]); `None` when it is not a reference.
pub fn split_reference(text: &str) -> Option<(&str, Vec<&str>)> {
    let mut parts = text.split('.');
    let root = parts.next()?;
    let path: Vec<&str> = parts.collect();
    let valid = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    (is_value_name(root) && path.iter().all(|p| valid(p))).then_some((root, path))
}
