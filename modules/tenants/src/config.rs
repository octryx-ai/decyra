//! Node `tenant_config`: the entry a signed per-tenant configuration
//! document holds for one tenant (e.g. its model pins), with the entry's
//! revision and digest and the document's generation. A tenant the
//! document does not list is no error: `listed` is false and `values`
//! empty, so a flow can fall back to its defaults.

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// One tenant's entry: the values its digest covers, and the fields it
/// does not cover (e.g. who approved it), apart.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigEntry {
    pub tenant: String,
    /// Goes up whenever the tenant's values change.
    pub revision: i64,
    pub sha256: String,
    pub values: Map<String, Value>,
    pub unsigned: Map<String, Value>,
}

/// One answer of a source: the entry (if the tenant is listed) and the
/// verified generation it comes from.
pub struct ConfigLookup {
    pub generation: Arc<str>,
    pub entry: Option<Arc<ConfigEntry>>,
}

/// Delivers a verified per-tenant configuration document.
pub trait TenantConfigSource: Send + Sync {
    /// Fails while the source has no verified generation.
    fn tenant_config(&self, tenant: &str) -> Result<ConfigLookup, String>;
}

pub(crate) struct ConfigType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ConfigSpec {
    /// Datasource that delivers the document, e.g. the authoring system.
    source: String,
    /// The tenant key (a template), e.g. `${nodes.tenant.tenant}`.
    tenant: Value,
}

struct ConfigNode {
    source: Arc<dyn TenantConfigSource>,
    tenant: Template,
}

impl NodeType for ConfigType {
    fn kind(&self) -> &'static str {
        "tenant_config"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ConfigSpec>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let fields = [
            ("tenant", "text"),
            ("listed", "boolean"),
            ("revision", "integer"),
            ("sha256", "text"),
            ("values", "any"),
            ("unsigned", "any"),
            ("generation", "text"),
        ];
        fields.map(|(p, k)| Variable::new(p, k)).into()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ConfigSpec = parse_config(config)?;
        let source = cx
            .connection(&config.source)?
            .native::<Arc<dyn TenantConfigSource>>()
            .ok_or_else(|| {
                format!(
                    "datasource '{}' delivers no tenant configuration",
                    config.source
                )
            })?;
        Ok(Box::new(ConfigNode {
            source: Arc::clone(&source),
            tenant: cx.template(&config.tenant)?,
        }))
    }
}

#[async_trait]
impl Node for ConfigNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let tenant = match ev.template(&self.tenant)? {
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            other => return Err(format!("tenant must be text or a number, got {other}")),
        };
        let lookup = self.source.tenant_config(&tenant)?;
        let generation = lookup.generation.as_ref();
        Ok(match lookup.entry {
            Some(entry) => json!({
                "tenant": tenant,
                "listed": true,
                "revision": entry.revision,
                "sha256": entry.sha256,
                "values": entry.values,
                "unsigned": entry.unsigned,
                "generation": generation,
            }),
            None => json!({
                "tenant": tenant, "listed": false, "revision": null, "sha256": null,
                "values": {}, "unsigned": {}, "generation": generation,
            }),
        })
    }
}
