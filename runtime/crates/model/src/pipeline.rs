//! Pipeline: ordered `steps` (block calls on named values, `crate::steps`)
//! or, the lower-level form, a DAG of `nodes`. Steps are lowered to nodes
//! when the bundle loads. The graph fields are core; what a node does is
//! decided by the module registered for its `type`.
//!
//! Values in configs are templates: a string containing `${expression}`
//! is evaluated at runtime, everything else is literal.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

pub use crate::steps::{Step, StepDefaults};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PipelineSpec {
    /// Deadline for the synchronous part, up to the response.
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Deadline for nodes that run after the response.
    #[serde(default = "default_background_timeout_ms")]
    pub background_timeout_ms: u64,
    /// Named sections for reading the flow (e.g. input, tenant, decide);
    /// nodes name theirs with `part`. Display and trace only.
    #[serde(default)]
    pub parts: Vec<Part>,
    /// The lower-level form: a DAG of nodes. With `steps`, the nodes they
    /// are lowered to.
    #[serde(default)]
    pub nodes: Vec<Node>,
    /// Block calls in order; each produces a named value.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// `timeoutMs` and `onError` for every step that does not set them.
    #[serde(default)]
    pub defaults: StepDefaults,
    /// Declared gauge families each successful run replaces: afterwards
    /// they hold exactly the series the run wrote (none when it wrote none).
    #[serde(default)]
    pub replace_gauges: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    /// What happens in this part, in one sentence.
    pub purpose: Option<String>,
    /// The phase it belongs to (a project's `section:`), for grouping.
    #[serde(default)]
    pub section: Option<String>,
}

fn default_timeout_ms() -> u64 {
    1_000
}

fn default_background_timeout_ms() -> u64 {
    30_000
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Expression; when false the node is skipped and yields `null`.
    pub when: Option<String>,
    /// The node's own deadline; the pipeline's still applies.
    pub timeout_ms: Option<u64>,
    /// The part the node belongs to (see `PipelineSpec::parts`).
    pub part: Option<String>,
    #[serde(default)]
    pub on_error: OnError,
    /// Where the node was written when a compiler produced it (see
    /// `Step::authored_at`); shown in traces.
    pub authored_at: Option<String>,
    /// Everything else; typed and validated by the node's module.
    #[serde(flatten)]
    pub config: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OnError {
    /// The execution fails (default).
    #[default]
    Fail,
    /// Continue with this value as the node output; it may be a template.
    Fallback(Value),
    /// Continue with `null`, as if the node's `when` were false.
    Skip,
}
