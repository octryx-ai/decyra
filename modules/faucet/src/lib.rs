//! Module `faucet`: Faucet connectors in two shapes. The `etl` node moves
//! records from a source to a sink (batch work, never on the request path);
//! the `faucet` trigger runs a pipeline per record a source delivers
//! (files, Kafka, S3 … depending on the enabled connector features).

mod bookmark;
mod etl;
mod trigger;

use decyra_sdk::Registry;
use serde::Deserialize;
use serde_json::{Map, Value};

decyra_sdk::register!("faucet", register);

fn register(registry: &mut Registry) {
    registry.node(etl::EtlType);
    registry.trigger(trigger::FaucetType);
}

/// A connector config passed to Faucet as given: not a Decyra template, and
/// Faucet's own `${env:…}` references are not expanded.
#[derive(Deserialize, Clone, schemars::JsonSchema)]
struct Connector {
    #[serde(rename = "type")]
    kind: String,
    #[serde(flatten)]
    config: Map<String, Value>,
}

impl Connector {
    fn config(&self) -> Value {
        Value::Object(self.config.clone())
    }
}
