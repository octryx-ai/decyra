//! Extension points. A module implements one or more of these traits and
//! registers them with [`crate::register!`]; the core never names a type.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::compile::CompileCx;
pub use crate::connect_cx::ConnectCx;
use crate::connection::{Connection, Connections};
use crate::eval::Eval;
use crate::event::{Event, Mode, RunResult};

/// Module-specific configuration: every field of a spec except `type`.
pub type Config = Map<String, Value>;

/// A kind of datasource, e.g. `dynamodb`.
#[async_trait]
pub trait DatasourceType: Send + Sync {
    fn kind(&self) -> &'static str;
    /// JSON Schema of the config, for editors and forms (`crate::schema_of`).
    fn schema(&self) -> Value;
    /// Validates `config` and opens the connection shared by all executions.
    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String>;
}

/// A kind of pipeline node, e.g. `lookup`: a building block a step calls.
pub trait NodeType: Send + Sync {
    fn kind(&self) -> &'static str;
    /// JSON Schema of the config, for editors and forms (`crate::schema_of`).
    fn schema(&self) -> Value;
    /// The block contract (typed inputs, outputs, parameters). By default
    /// derived from `schema`: every field a parameter, outputs open. A step
    /// binds each input to a value reference; `compile` then finds it in
    /// the config as a template (`"${nodes.country.code}"`).
    fn contract(&self) -> decyra_model::contract::Contract {
        decyra_model::contract::Contract::from_config_schema(self.kind(), "1.0.0", &self.schema())
    }
    /// True when the node acts on the outside only through datasource
    /// connections, which a simulation can replace. Unknown means no.
    fn simulatable(&self) -> bool {
        false
    }

    /// Validates `config` once per revision and resolves everything it needs.
    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String>;

    /// What a block of this config reads from its input and gives, by
    /// name (`crate::Ports`), when the config tells it (a model); lets a
    /// caller bind the block to its own names. `None`: it does not tell.
    fn ports(
        &self,
        _config: &Config,
        _cx: &mut CompileCx<'_>,
    ) -> Result<Option<crate::Ports>, String> {
        Ok(None)
    }

    /// The values a node of this config puts out, with their type, for the
    /// variable catalog (e.g. what rules may use). Unknown: none listed.
    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        Vec::new()
    }

    /// The values a node of this config hands to a rule set, by the name
    /// its rules read them, with the template each comes from (e.g. the
    /// `inputs` of a `rules` node). The catalog lists them under that name,
    /// typed like the value the template takes. Unknown: none.
    fn rule_inputs(&self, _config: &Config) -> Vec<(String, Value)> {
        Vec::new()
    }
}

/// What a node type may use to list its outputs: the connections and the
/// bundle's text files (e.g. a schema the node reads).
pub struct OutputsCx<'a> {
    pub connections: &'a Connections,
    files: &'a dyn Fn(&str) -> Option<&'a str>,
}

impl<'a> OutputsCx<'a> {
    pub fn new(connections: &'a Connections, files: &'a dyn Fn(&str) -> Option<&'a str>) -> Self {
        Self { connections, files }
    }

    pub fn file(&self, path: &str) -> Option<&'a str> {
        (self.files)(path)
    }
}

/// Compares two versions of a file a module reads (e.g. a profile schema)
/// before a release: the workbench call `/<kind>-changes`.
pub trait ChangeCheck: Send + Sync {
    /// The name in the call, e.g. `profile` for `/profile-changes`.
    fn kind(&self) -> &'static str;
    /// `old` is `None` for a new file; `uses(name)` lists where the draft
    /// reads a name (`[{pipeline, node, kind, file?}]`).
    fn compare(
        &self,
        old: Option<&Value>,
        new: &Value,
        uses: &dyn Fn(&str) -> Vec<Value>,
    ) -> Result<Value, String>;
}

/// One value a node puts out: its path below the node (`""` is the whole
/// output, `values.country` a field) and its business type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub path: String,
    /// A field type (`text`, `number`, `boolean`, `list`, …) or `any`.
    pub kind: String,
    pub unit: Option<String>,
}

impl Variable {
    pub fn new(path: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            kind: kind.into(),
            unit: None,
        }
    }
}

/// A compiled node; runs once per execution.
#[async_trait]
pub trait Node: Send + Sync {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String>;

    /// The output as a script value, for blocks that compute natively:
    /// floats keep NaN and ±inf (JSON has neither), and nothing goes
    /// through JSON. `None`: the node only has `run`.
    fn run_value(&self, _ev: &mut Eval<'_>) -> Option<Result<rhai::Dynamic, String>> {
        None
    }

    /// The output when a script calls the node by name (`run_block`):
    /// synchronous, inside the script's run and deadline. Defaults to
    /// `run_value`; a node whose step should keep its own `run` (e.g. a
    /// step value handed on as JSON) answers here only. `None`: scripts
    /// cannot call it.
    fn run_in_script(&self, ev: &mut Eval<'_>) -> Option<Result<rhai::Dynamic, String>> {
        self.run_value(ev)
    }
}

/// A kind of entrypoint, e.g. `http` or `sqs`.
pub trait TriggerType: Send + Sync {
    fn kind(&self) -> &'static str;
    /// JSON Schema of the config, for editors and forms (`crate::schema_of`).
    fn schema(&self) -> Value;
    fn prepare(&self, config: &Config, cx: &TriggerCx<'_>) -> Result<Box<dyn Trigger>, String>;
}

/// What a trigger module may use while preparing.
pub struct TriggerCx<'a> {
    pub connections: &'a Connections,
    files: &'a dyn Fn(&str) -> Option<&'a str>,
}

impl<'a> TriggerCx<'a> {
    pub fn new(connections: &'a Connections, files: &'a dyn Fn(&str) -> Option<&'a str>) -> Self {
        Self { connections, files }
    }

    /// A bundle file, e.g. a JSON Schema.
    pub fn file(&self, path: &str) -> Result<&'a str, String> {
        (self.files)(path).ok_or_else(|| format!("file '{path}' not found"))
    }
}

/// A prepared entrypoint of one revision.
pub trait Trigger: Send + Sync {
    /// Request/response triggers served by the processor's HTTP server.
    fn route(&self) -> Option<HttpRoute> {
        None
    }

    /// Long-running triggers (queues, schedules) run until `token` is cancelled;
    /// their tasks belong to `tasks` so shutdown can drain them.
    fn start(&self, _runner: Arc<dyn Runner>, _tasks: &TaskTracker, _token: CancellationToken) {}
}

#[derive(Clone)]
pub struct HttpRoute {
    /// Upper-case method, e.g. `POST`.
    pub method: String,
    /// Path with `{param}` segments.
    pub path: String,
    /// JSON Schema the request body must satisfy.
    pub input_schema: Option<Value>,
    /// Checks the caller before anything runs; `None` means public.
    pub authorizer: Option<Arc<dyn Authorizer>>,
}

/// Decides whether a request may run, from its `Authorization` header.
#[async_trait]
pub trait Authorizer: Send + Sync {
    /// The caller's claims (available to pipelines as `meta.auth`), or why
    /// the request is refused. The reason is logged, never sent to the caller.
    async fn authorize(&self, authorization: Option<&str>) -> Result<Value, String>;
}

/// Runs building blocks whose code is not Rhai, e.g. `WebAssembly`.
pub trait BlockRuntime: Send + Sync {
    /// The implementation key in a block, e.g. `wasm`.
    fn kind(&self) -> &'static str;
    /// Prepares the code once per revision (checks and compiles it);
    /// `limits` are the block's own (time, memory …).
    fn prepare(&self, code: &[u8], limits: &Config) -> Result<Arc<dyn BlockBody>, String>;
}

/// Prepared block code: outputs from `input` and `settings`.
#[async_trait]
pub trait BlockBody: Send + Sync {
    async fn run(
        &self,
        input: Value,
        settings: Value,
        deadline: std::time::Instant,
    ) -> Result<Value, String>;
}

/// A business type of input fields, e.g. `ip` or `country`: checks and
/// normalizes a value, hides it in records when it is sensitive, and says
/// whether an unknown field looks like one.
pub trait FieldType: Send + Sync {
    fn kind(&self) -> &'static str;
    /// The normalized value (e.g. trimmed, upper case), or why it is not one.
    fn check(&self, value: &Value) -> Result<Value, String>;
    /// How telling a match is when guessing the type of an unknown field:
    /// the most specific type that accepts a value wins (`text` is 0).
    fn specificity(&self) -> u8;
    /// True when records must not show the value.
    fn sensitive(&self) -> bool {
        false
    }
    /// How records show a sensitive value.
    fn mask(&self, _value: &Value) -> Value {
        Value::String("***".into())
    }
    /// JSON Schema of a value as callers should send it (for API documents).
    fn schema(&self) -> Value {
        serde_json::json!({"type": "string"})
    }
    /// The other forms a value can be passed on in (a field's `as`), e.g.
    /// `epochSeconds` for a timestamp.
    fn forms(&self) -> &'static [&'static str] {
        &[]
    }
    /// `value` checked and in `form` (one of `forms`), or why it is not one.
    fn convert(&self, _value: &Value, form: &str) -> Result<Value, String> {
        Err(format!("type '{}' has no form '{form}'", self.kind()))
    }
    /// The type with a field's own `options` (e.g. lengths, a checksum, a
    /// mask), or why it takes none or not these.
    fn configured(&self, _options: &Value) -> Result<Arc<dyn FieldType>, String> {
        Err(format!("type '{}' takes no options", self.kind()))
    }
}

/// Functions for scripts and expressions, e.g. statistics.
pub trait ScriptPackage: Send + Sync {
    fn register(&self, engine: &mut rhai::Engine);
}

/// Runs the entrypoint's pipeline; implemented by the processor.
#[async_trait]
pub trait Runner: Send + Sync {
    async fn run(&self, event: Event, mode: Mode) -> RunResult;
}
