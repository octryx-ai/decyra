//! Module `rules`: node `rules` runs an ordered final rule set once on values
//! from the pipeline, with the semantics of `canonical-rule-engine` contract
//! v1: the first firing rule's actions, the score totals of every firing
//! rule, reference lists. The rule set comes from bundle files (compiled once
//! per revision) or from a datasource that offers a `RuleSource`: by name
//! or id and tenant, or as the rule set a tenant runs for a template (its
//! own or inherited); such a rule set names itself in the output.

mod decider;
mod info;
mod pick;
mod values;

use std::sync::Arc;

use canonical_rule_engine::RuleSet;
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Registry, Table, Template, Variable,
    async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

pub use decider::{Decider, Effective, Identity, RuleSource};

decyra_sdk::register!("rules", register);

fn register(registry: &mut Registry) {
    registry.node(RulesType);
    registry.node(info::InfoType);
}

struct RulesType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RulesConfig {
    /// Bundle file with the rule set (JSON or YAML, `schema_version` 1).
    rules: Option<String>,
    /// Bundle file with the reference lists the rules name:
    /// `[{"id": 41, "values": ["CH", "LI"]}]`.
    lists: Option<String>,
    /// Instead of `rules`: a datasource that delivers rule sets, e.g. the
    /// approved rule sets of an authoring system.
    source: Option<String>,
    /// With `source`: the rule set, by name or id (a template, e.g. a
    /// tenant property `${nodes.tenant.values.request_policy}`); a name of
    /// the tenant wins over an id. Or `{template: <name>}`: the rule set the
    /// tenant runs for that template, its own or inherited.
    rule_set: Option<Value>,
    /// With `source`: whose rule set (a template, e.g. `${event.tenant}`);
    /// by template the tenant key the source publishes the mapping with.
    tenant: Option<Value>,
    /// The variables by technical name (case is ignored). Text as is, numbers
    /// in decimal, booleans `true`/`false`; `null` is an absent value.
    inputs: Value,
    /// Each entry of `fired` also has the rule's `actions` (`{variable:
    /// value}`), e.g. to list every firing rule with what it sets.
    #[serde(default)]
    fired_actions: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    id: u64,
    values: Vec<String>,
}

enum Rules {
    Fixed(Arc<Decider>),
    Sourced {
        source: Arc<dyn RuleSource>,
        rule_set: Template,
        tenant: Template,
    },
}

struct RulesNode {
    rules: Rules,
    inputs: Template,
    fired_actions: bool,
}

impl NodeType for RulesType {
    fn kind(&self) -> &'static str {
        "rules"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<RulesConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let mut outputs = vec![
            Variable::new("outputs", "any"),
            Variable::new("fired", "list"),
            Variable::new("unevaluable", "list"),
        ];
        if config.contains_key("source") {
            let rule_set = config.get("ruleSet");
            outputs.extend(pick::identity_outputs("ruleSet.", rule_set));
        }
        outputs
    }

    /// The variables of `inputs` when it maps them one by one; a single
    /// template for all of them (`inputs: "${…}"`) names none.
    fn rule_inputs(&self, config: &Config) -> Vec<(String, Value)> {
        let inputs = config.get("inputs").and_then(Value::as_object);
        (inputs.into_iter().flatten())
            .map(|(name, template)| (name.clone(), template.clone()))
            .collect()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: RulesConfig = parse_config(config)?;
        let rules = match (&config.rules, &config.source) {
            (Some(file), None) if config.rule_set.is_none() && config.tenant.is_none() => {
                Rules::Fixed(Arc::new(from_bundle(cx, file, config.lists.as_deref())?))
            }
            (None, Some(source)) if config.lists.is_none() => sourced(cx, source, &config)?,
            _ => {
                return Err(
                    "give either rules (with lists) or source with ruleSet and tenant".into(),
                );
            }
        };
        Ok(Box::new(RulesNode {
            rules,
            inputs: cx.template(&config.inputs)?,
            fired_actions: config.fired_actions,
        }))
    }
}

fn from_bundle(cx: &CompileCx<'_>, file: &str, lists: Option<&str>) -> Result<Decider, String> {
    let rule_set: RuleSet =
        typed(file, cx.file(file)?).map_err(|e| format!("rules '{file}': {e}"))?;
    let lists = match lists {
        Some(file) => {
            let lists: Vec<List> =
                typed(file, cx.file(file)?).map_err(|e| format!("lists '{file}': {e}"))?;
            lists
                .into_iter()
                .map(|l| (l.id, l.values.into_iter().collect()))
                .collect()
        }
        None => std::collections::HashMap::default(),
    };
    Decider::new(rule_set, lists).map_err(|e| format!("rules '{file}': {e}"))
}

/// A rule set or list file of the bundle, YAML or JSON by its extension.
fn typed<T: serde::de::DeserializeOwned>(file: &str, text: &str) -> Result<T, String> {
    if !decyra_sdk::data_file::is_yaml(file) {
        return serde_json::from_str(text).map_err(|e| e.to_string());
    }
    let value = decyra_sdk::data_file::parse(file, text)?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

fn sourced(cx: &mut CompileCx<'_>, name: &str, config: &RulesConfig) -> Result<Rules, String> {
    let (Some(rule_set), Some(tenant)) = (&config.rule_set, &config.tenant) else {
        return Err("source needs ruleSet and tenant".into());
    };
    let source = cx
        .connection(name)?
        .native::<Arc<dyn RuleSource>>()
        .ok_or_else(|| format!("datasource '{name}' delivers no rule sets"))?;
    Ok(Rules::Sourced {
        source: Arc::clone(&source),
        rule_set: cx.template(rule_set)?,
        tenant: cx.template(tenant)?,
    })
}

#[async_trait]
impl Node for RulesNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        self.decide(ev)
    }

    /// Called from a script (`run_block`): deciding waits for nothing, a
    /// sourced rule set is the one its source holds in memory. Without one
    /// yet (e.g. no verified generation pulled), the call fails with the
    /// source's error; the step's own path and `onError` stay as they are.
    fn run_in_script(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.decide(ev).map(|value| Table::of(&value)))
    }
}

impl RulesNode {
    fn decide(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let inputs = ev.template(&self.inputs)?;
        match &self.rules {
            Rules::Fixed(decider) => decider.decide_with(&inputs, self.fired_actions),
            Rules::Sourced {
                source,
                rule_set,
                tenant,
            } => {
                let (wanted, tenant) = (ev.template(rule_set)?, ev.template(tenant)?);
                let picked = pick::pick(source.as_ref(), wanted, tenant)?;
                let mut output = picked.decider.decide_with(&inputs, self.fired_actions)?;
                if let Some(identity) = output.get_mut("ruleSet") {
                    pick::add(identity, &picked.extra);
                }
                Ok(output)
            }
        }
    }
}
