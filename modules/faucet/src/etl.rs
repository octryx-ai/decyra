//! The `etl` node: one Faucet job from a source to a sink.

use std::sync::Arc;

use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, async_trait, parse_config};
use faucet_core::Pipeline;
use faucet_registry::{
    AuthCatalog, auth_catalog, build_sink, build_source, validate_sink_config,
    validate_source_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Connector;

pub struct EtlType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EtlConfig {
    /// The Faucet source connector, `{type, …}`, passed to Faucet as given.
    source: Connector,
    /// The Faucet sink connector, `{type, …}`, passed to Faucet as given.
    sink: Connector,
}

struct Etl {
    source: Connector,
    sink: Connector,
    auth: Arc<AuthCatalog>,
}

impl NodeType for EtlType {
    fn kind(&self) -> &'static str {
        "etl"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<EtlConfig>()
    }

    fn compile(&self, config: &Config, _cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: EtlConfig = parse_config(config)?;
        let source = Value::Object(config.source.config.clone());
        validate_source_config(&config.source.kind, "source", source).map_err(|e| e.to_string())?;
        let sink = Value::Object(config.sink.config.clone());
        validate_sink_config(&config.sink.kind, "sink", sink).map_err(|e| e.to_string())?;
        let auth = auth_catalog::build_auth_catalog(None).map_err(|e| e.to_string())?;
        Ok(Box::new(Etl {
            source: config.source,
            sink: config.sink,
            auth: Arc::new(auth),
        }))
    }
}

/// Output: `{"recordsWritten": n}`. The job is bounded by the node deadline.
#[async_trait]
impl Node for Etl {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let job = async {
            let source_config = Value::Object(self.source.config.clone());
            let source = build_source(&self.source.kind, source_config, &self.auth, None).await;
            let source = source.map_err(|e| e.to_string())?;
            let sink_config = Value::Object(self.sink.config.clone());
            let sink = build_sink(&self.sink.kind, sink_config, &self.auth)
                .await
                .map_err(|e| e.to_string())?;
            let result = Pipeline::new(source.as_ref(), sink.as_ref()).run().await;
            result.map_err(|e| e.to_string())
        };
        let result = tokio::time::timeout_at(ev.deadline.into(), job)
            .await
            .map_err(|_| "deadline exceeded".to_owned())??;
        Ok(json!({ "recordsWritten": result.records_written }))
    }
}
