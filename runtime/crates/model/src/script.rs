//! Script spec: a Rhai script file inside the bundle.

use std::collections::BTreeMap;

use serde::Deserialize;

/// A block a script calls by name: `{<block>: {<its config>}}`.
pub type ScriptBlock = BTreeMap<String, serde_json::Map<String, serde_json::Value>>;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScriptSpec {
    /// Bundle-relative path.
    pub file: String,
    /// Nesting depth of one expression this bundle needs (generated scripts
    /// with deep `if` chains); the revision's script engine takes the
    /// largest value of all scripts if it is above the process limit.
    #[serde(default)]
    pub max_expr_depth: Option<usize>,
    /// Blocks the scripts of this bundle call by name (`run_block(name,
    /// input)`), compiled at load like a step: `{name: {fuzzy: {from:
    /// "${input}", model: …}}}`, or a script with its own data: `{name:
    /// {rhai: {scriptRef, data: [{name, file, …}], settings}}}`. The names
    /// are shared by all scripts.
    #[serde(default)]
    pub blocks: BTreeMap<String, ScriptBlock>,
}

/// The highest `maxExprDepth` a bundle may ask for: the depth is checked
/// recursively on the thread's stack.
pub const MAX_EXPR_DEPTH: usize = 256;
