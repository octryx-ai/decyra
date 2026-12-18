//! Node `ip_lookup`: one address in the address indexes of the current
//! generation of a reference datasource. Output: `ip` (the address read,
//! an IPv4-mapped IPv6 address as IPv4, or `null` when the text is not an
//! address) and per index the value of the most specific match or `null`;
//! each index reads a mapped address as its `mapped` says.

use std::net::IpAddr;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::data::ReferenceSource;
use crate::nodes::source;

pub(crate) struct LookupType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LookupConfig {
    /// The `reference` store of format `mmdb` the addresses are looked up in.
    source: String,
    /// The address (a template).
    ip: Value,
    /// The indexes to ask; all of the datasource's by default.
    #[serde(default)]
    indexes: Vec<String>,
}

struct Lookup {
    source: Arc<dyn ReferenceSource>,
    ip: Template,
    indexes: Vec<String>,
}

impl NodeType for LookupType {
    fn kind(&self) -> &'static str {
        "ip_lookup"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<LookupConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let names = parse_config::<LookupConfig>(config).map_or_else(|_| Vec::new(), |c| c.indexes);
        let mut outputs = vec![Variable::new("ip", "text")];
        outputs.extend(names.into_iter().map(|name| Variable::new(name, "any")));
        outputs
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: LookupConfig = parse_config(config)?;
        let source = source(cx, &config.source)?;
        let declared = source.indexes();
        if declared.is_empty() {
            return Err(format!(
                "datasource '{}' declares no indexes",
                config.source
            ));
        }
        if let Some(unknown) = config.indexes.iter().find(|n| !declared.contains(n)) {
            return Err(format!(
                "datasource '{}' has no index '{unknown}'",
                config.source
            ));
        }
        let indexes = if config.indexes.is_empty() {
            declared
        } else {
            config.indexes
        };
        Ok(Box::new(Lookup {
            source,
            ip: cx.template(&config.ip)?,
            indexes,
        }))
    }
}

#[async_trait]
impl Node for Lookup {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let reference = self.source.current()?;
        let ip = match ev.template(&self.ip)? {
            Value::String(text) => text.trim().parse::<IpAddr>().ok(),
            _ => None,
        };
        let mut out = Map::with_capacity(self.indexes.len() + 1);
        out.insert(
            "ip".into(),
            ip.map_or(Value::Null, |ip| ip.to_canonical().to_string().into()),
        );
        for name in &self.indexes {
            let index = reference.index(name);
            let found = ip.and_then(|ip| index?.get(ip)).cloned();
            out.insert(name.clone(), found.unwrap_or(Value::Null));
        }
        Ok(Value::Object(out))
    }
}
