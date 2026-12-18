//! Block: a building block an admin provides for flows. Its contract says
//! what goes in (inputs), what may be set (settings) and what comes out
//! (outputs), each with a business type; the implementation is a Rhai
//! script, a preset of another block, or a small flow of its own.
//! Blocks are versioned (`major.minor.patch`); a node pins one version.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::pipeline::Node;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BlockSpec {
    /// The library it belongs to, e.g. `risk`.
    pub library: String,
    /// `major.minor.patch`; a breaking contract change needs a new major.
    pub version: String,
    pub title: Option<String>,
    /// How the flow editor reads it, with `{name}` for inputs and settings.
    pub sentence: Option<String>,
    #[serde(default)]
    pub inputs: BTreeMap<String, Field>,
    #[serde(default)]
    pub outputs: BTreeMap<String, Field>,
    #[serde(default)]
    pub settings: BTreeMap<String, Setting>,
    /// Datasources the block uses (composite blocks); checked at load.
    #[serde(default)]
    pub needs: Vec<String>,
    /// The block's own deadline; a node's `timeoutMs` may only shorten it.
    pub timeout_ms: Option<u64>,
    pub implementation: Implementation,
    #[serde(default)]
    pub tests: Vec<BlockTest>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Field {
    #[serde(rename = "type")]
    pub kind: FieldType,
    /// E.g. `EUR`, `points`, `ms`; shown, not converted.
    pub unit: Option<String>,
    /// May be missing or `null`.
    #[serde(default)]
    pub optional: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Number,
    Integer,
    Text,
    Boolean,
    List,
    Map,
    Any,
}

#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Setting {
    #[serde(rename = "type")]
    pub kind: FieldType,
    /// Used when the node does not set it; without one the node must.
    pub default: Option<Value>,
    /// May come from a tenant property (a template); otherwise the node
    /// must give a fixed value.
    #[serde(default)]
    pub tenant_property: TenantProperty,
    pub unit: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TenantProperty {
    #[default]
    No,
    Allowed,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub enum Implementation {
    /// A script that sees `input` and `settings` and returns the outputs.
    Rhai {
        #[serde(rename = "scriptRef")]
        script_ref: String,
    },
    /// Another block (`name@version`) with some settings fixed.
    Preset {
        block: String,
        settings: Map<String, Value>,
    },
    /// A small flow: its nodes read `event.input` and `event.settings`;
    /// `output` (a template over its nodes) is the block's result. Node
    /// types of Rust plugins are used in blocks this way.
    Composite { nodes: Vec<Node>, output: Value },
    /// A `WebAssembly` component from the bundle, pinned by SHA-256; it gets
    /// `{input, settings}` and returns the outputs (JSON). `limits` bound
    /// time and memory (see the `wasm` module).
    Wasm {
        file: String,
        sha256: String,
        #[serde(default)]
        limits: Map<String, Value>,
    },
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlockTest {
    pub name: String,
    #[serde(default)]
    pub input: Map<String, Value>,
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// Outputs that must come out (others are not compared).
    pub expect: Map<String, Value>,
}

impl FieldType {
    /// True when `value` has this type (`null` never does).
    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Number => value.is_number(),
            Self::Integer => value.is_i64() || value.is_u64(),
            Self::Text => value.is_string(),
            Self::Boolean => value.is_boolean(),
            Self::List => value.is_array(),
            Self::Map => value.is_object(),
            Self::Any => !value.is_null(),
        }
    }
}

/// `major.minor.patch` as numbers.
pub fn semver(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|p| p.parse::<u64>().ok());
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(Some(a)), Some(Some(b)), Some(Some(c)), None) => Some((a, b, c)),
        _ => None,
    }
}

/// What a new version changes for the flows that use the old one: every
/// reason it breaks them (empty: compatible).
pub fn breaking_changes(old: &BlockSpec, new: &BlockSpec) -> Vec<String> {
    let mut reasons = Vec::new();
    for (name, field) in &old.inputs {
        match new.inputs.get(name) {
            None => reasons.push(format!("input '{name}' removed")),
            Some(now) if now.kind != field.kind => {
                reasons.push(format!("input '{name}' changed its type"));
            }
            Some(_) => {}
        }
    }
    for (name, field) in &new.inputs {
        if !field.optional && !old.inputs.contains_key(name) {
            reasons.push(format!("new required input '{name}'"));
        }
    }
    for (name, field) in &old.outputs {
        match new.outputs.get(name) {
            None => reasons.push(format!("output '{name}' removed")),
            Some(now) if now.kind != field.kind || (now.optional && !field.optional) => {
                reasons.push(format!("output '{name}' changed"));
            }
            Some(_) => {}
        }
    }
    for (name, setting) in &old.settings {
        match new.settings.get(name) {
            None => reasons.push(format!("setting '{name}' removed")),
            Some(now) if now.kind != setting.kind => {
                reasons.push(format!("setting '{name}' changed its type"));
            }
            Some(_) => {}
        }
    }
    for (name, setting) in &new.settings {
        if setting.default.is_none() && !old.settings.contains_key(name) {
            reasons.push(format!("new setting '{name}' without default"));
        }
    }
    reasons
}
