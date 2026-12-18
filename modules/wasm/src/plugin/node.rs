//! A plugin block as a node type: a step's inputs become templates over
//! its slots, its parameters wire values once at load; each run converts
//! the inputs, calls the plugin (on the blocking pool when it may wait for
//! I/O) and returns the record of outputs.

use std::sync::Arc;

use decyra_sdk::contract::{Contract, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait};
use serde_json::{Map, Value, json};

use super::bindings::{Node as Wire, WitContract};
use super::contract::kind;
use super::host::Access;
use super::instance::Plugin;
use super::value::{from_nodes, to_nodes};
use crate::limits::Limits;

/// Block number `index` of `plugin`, with what its steps may reach.
pub(crate) struct PluginBlock {
    pub plugin: Arc<Plugin>,
    pub index: u32,
    pub contract: Contract,
    pub limits: Limits,
    /// Tables, HTTP prefixes and secrets of the plugin's grants; the granted
    /// sources are connected when a step compiles.
    pub access: Access,
    pub sources: Vec<String>,
}

impl PluginBlock {
    fn wit(&self) -> &WitContract {
        &self.plugin.blocks[self.index as usize]
    }

    fn access(&self, cx: &CompileCx<'_>) -> Result<Arc<Access>, String> {
        let mut sources = Vec::with_capacity(self.sources.len());
        for name in &self.sources {
            let state = cx.connection(name)?.state.clone();
            let state =
                state.ok_or_else(|| format!("datasource '{name}' cannot be read by key"))?;
            sources.push((name.clone(), state));
        }
        Ok(Arc::new(Access {
            tables: self.access.tables.clone(),
            sources,
            http: self.access.http.clone(),
            secrets: self.access.secrets.clone(),
        }))
    }
}

impl NodeType for PluginBlock {
    fn kind(&self) -> &'static str {
        "plugin"
    }

    fn schema(&self) -> Value {
        json!({})
    }

    fn contract(&self) -> Contract {
        self.contract.clone()
    }

    /// Sources go through datasource connections, which a simulation
    /// replaces; HTTP would leave the host.
    fn simulatable(&self) -> bool {
        !self.plugin.imports.iter().any(|i| i == "http")
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let wit = self.wit();
        let mut inputs = Vec::with_capacity(wit.inputs.len());
        for port in &wit.inputs {
            let template = config.get(&port.name).map(|v| cx.template(v)).transpose()?;
            inputs.push((port.name.clone(), kind(port.kind), template));
        }
        let mut params = Vec::with_capacity(wit.params.len());
        for port in &wit.params {
            let value = config.get(&port.name).unwrap_or(&Value::Null);
            params.push(
                to_nodes(value, kind(port.kind))
                    .map_err(|e| format!("parameter '{}': {e}", port.name))?,
            );
        }
        Ok(Box::new(PluginNode {
            plugin: Arc::clone(&self.plugin),
            index: self.index,
            inputs,
            params: Arc::new(params),
            outputs: wit.outputs.iter().map(|p| p.name.clone()).collect(),
            access: self.access(cx)?,
            limits: self.limits,
        }))
    }
}

struct PluginNode {
    plugin: Arc<Plugin>,
    index: u32,
    inputs: Vec<(String, ValueType, Option<Template>)>,
    params: Arc<Vec<Vec<Wire>>>,
    outputs: Vec<String>,
    access: Arc<Access>,
    limits: Limits,
}

#[async_trait]
impl Node for PluginNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let mut inputs = Vec::with_capacity(self.inputs.len());
        for (name, kind, template) in &self.inputs {
            let value = template
                .as_ref()
                .map(|t| ev.template(t))
                .transpose()?
                .unwrap_or(Value::Null);
            inputs.push(to_nodes(&value, *kind).map_err(|e| format!("input '{name}': {e}"))?);
        }
        let (plugin, params, access) = (
            Arc::clone(&self.plugin),
            Arc::clone(&self.params),
            Arc::clone(&self.access),
        );
        let (index, deadline) = (self.index, self.limits.deadline(ev.deadline));
        let runtime = tokio::runtime::Handle::current();
        // Pure computation (no source, no HTTP) runs right here, bounded by
        // fuel and time; a hop to the blocking pool would cost ~5 µs.
        // Calls that wait for I/O block their thread, so they go there.
        let outputs = if plugin.waits() {
            tokio::task::spawn_blocking(move || {
                plugin.call(index, &inputs, &params, &access, deadline, runtime)
            })
            .await
            .map_err(|e| format!("plugin call failed: {e}"))??
        } else {
            plugin.call(index, &inputs, &params, &access, deadline, runtime)?
        };
        let mut record = Map::with_capacity(self.outputs.len());
        for (name, nodes) in self.outputs.iter().zip(&outputs) {
            record.insert(
                name.clone(),
                from_nodes(nodes).map_err(|e| format!("output '{name}': {e}"))?,
            );
        }
        Ok(Value::Object(record))
    }
}
