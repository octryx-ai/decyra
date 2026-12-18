//! Which sourced rule set a node runs: `ruleSet` names one by name or id,
//! or asks for the one a tenant runs for a template (`{template: …}`, its
//! own or inherited, as the source publishes it).

use std::sync::Arc;

use decyra_sdk::Variable;
use serde_json::{Map, Value, json};

use crate::{Decider, RuleSource};

/// The rule set and what its identity gains when picked by template:
/// `template` and `inheritedFrom`.
pub(crate) struct Picked {
    pub decider: Arc<Decider>,
    pub extra: Map<String, Value>,
}

impl Picked {
    /// The rule set's identity with the template's part.
    pub fn identity(&self) -> Result<Value, String> {
        let mut identity = self
            .decider
            .identity()
            .ok_or("the rule set does not name itself")?;
        add(&mut identity, &self.extra);
        Ok(identity)
    }
}

/// Adds `extra` to an identity object.
pub(crate) fn add(identity: &mut Value, extra: &Map<String, Value>) {
    if let Some(identity) = identity.as_object_mut() {
        identity.extend(extra.clone());
    }
}

pub(crate) fn pick(
    source: &dyn RuleSource,
    wanted: Value,
    tenant: Value,
) -> Result<Picked, String> {
    let tenant = tenant_text(tenant)?;
    if let Value::Object(map) = wanted {
        let found = source.effective(&template(&map)?, &tenant)?;
        let extra = Map::from_iter([
            ("template".to_owned(), json!(found.template)),
            ("inheritedFrom".to_owned(), json!(found.inherited_from)),
        ]);
        return Ok(Picked {
            decider: found.decider,
            extra,
        });
    }
    let decider = source.decider(&named(wanted)?, &tenant)?;
    Ok(Picked {
        decider,
        extra: Map::new(),
    })
}

/// The identity's catalog entries; with `template` when `ruleSet` asks
/// for one.
pub(crate) fn identity_outputs(prefix: &str, rule_set: Option<&Value>) -> Vec<Variable> {
    let mut fields = vec![
        ("id", "integer"),
        ("name", "text"),
        ("version", "integer"),
        ("tenant", "integer"),
        ("decidesHash", "text"),
        ("generation", "text"),
    ];
    if rule_set.is_some_and(|r| r.get("template").is_some()) {
        fields.extend([("template", "text"), ("inheritedFrom", "text")]);
    }
    fields
        .into_iter()
        .map(|(path, kind)| Variable::new(format!("{prefix}{path}"), kind))
        .collect()
}

/// `{template: name}`: the template's name, not empty.
fn template(map: &Map<String, Value>) -> Result<String, String> {
    match (map.len(), map.get("template")) {
        (1, Some(Value::String(name))) if !name.trim().is_empty() => Ok(name.clone()),
        _ => Err("ruleSet as an object is {template: <name>}, with a name".into()),
    }
}

/// A tenant given as text or a number.
fn tenant_text(value: Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        other => Err(format!("tenant must be text or a number, got {other}")),
    }
}

/// The rule set a value names: text, or an integer id.
fn named(value: Value) -> Result<String, String> {
    match value {
        Value::String(name) if !name.trim().is_empty() => Ok(name),
        Value::Number(id) if id.is_i64() || id.is_u64() => Ok(id.to_string()),
        Value::Null | Value::String(_) => {
            Err("ruleSet names no rule set (empty), e.g. an unset tenant property".into())
        }
        other => Err(format!("ruleSet must be a name or an id, got {other}")),
    }
}
