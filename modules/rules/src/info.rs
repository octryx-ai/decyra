//! Node `rule_set_info`: which rule set a name, id or template picks for a
//! tenant (`{id, name, version, decidesHash, generation}`, by template also
//! `template` and `inheritedFrom`), without running it, e.g. for an event
//! that records the policy in force. `variables` names the inputs the rule
//! set reads, so a flow can build only those (once per `decidesHash`).

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::Value;

use crate::RuleSource;

pub(crate) struct InfoType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InfoConfig {
    /// A datasource that delivers rule sets.
    source: String,
    /// The rule set by name or id (a template), or `{template: <name>}`,
    /// as for `rules`.
    rule_set: Value,
    /// Whose rule set (a template).
    tenant: Value,
}

struct Info {
    source: Arc<dyn RuleSource>,
    rule_set: Template,
    tenant: Template,
}

impl NodeType for InfoType {
    fn kind(&self) -> &'static str {
        "rule_set_info"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<InfoConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let mut outputs = crate::pick::identity_outputs("", config.get("ruleSet"));
        outputs.push(Variable::new("variables", "list"));
        outputs
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: InfoConfig = parse_config(config)?;
        let source = cx
            .connection(&config.source)?
            .native::<Arc<dyn RuleSource>>()
            .ok_or_else(|| format!("datasource '{}' delivers no rule sets", config.source))?;
        Ok(Box::new(Info {
            source: Arc::clone(&source),
            rule_set: cx.template(&config.rule_set)?,
            tenant: cx.template(&config.tenant)?,
        }))
    }
}

#[async_trait]
impl Node for Info {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let (wanted, tenant) = (ev.template(&self.rule_set)?, ev.template(&self.tenant)?);
        let picked = crate::pick::pick(self.source.as_ref(), wanted, tenant)?;
        let mut info = picked.identity()?;
        info["variables"] = Value::from(picked.decider.variables().to_vec());
        Ok(info)
    }
}
