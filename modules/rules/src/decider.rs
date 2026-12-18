//! One compiled rule set with its reference lists, and where rule sets come
//! from when they are not bundle files.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use canonical_rule_engine::{Engine, Limits, ListMembership, Outcome, RuleSet, TraceCode, Usage};
use serde_json::{Map, Value, json};

use crate::values;

/// Rule sets by name and tenant, kept current by their source (e.g. a
/// datasource that pulls approved rule sets). A datasource offers it as its
/// `native` handle: `Arc<dyn RuleSource>`.
pub trait RuleSource: Send + Sync {
    /// The current rule set of `tenant` that `wanted` names: by its name,
    /// else by its id; an error when there is none.
    fn decider(&self, wanted: &str, tenant: &str) -> Result<Arc<Decider>, String>;

    /// The rule set `tenant` runs for `template`, as the source publishes
    /// it: the tenant's own or one it inherits.
    fn effective(&self, _template: &str, _tenant: &str) -> Result<Effective, String> {
        Err("this source does not pick rule sets by template".into())
    }
}

/// The rule set a tenant runs for a template.
pub struct Effective {
    pub decider: Arc<Decider>,
    /// The template as the source names it.
    pub template: String,
    /// The tenant whose rule set it is, when inherited.
    pub inherited_from: Option<String>,
}

/// Which approved rule set decides, as its source identifies it, so events
/// can record the policy behind a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: i64,
    pub name: Option<String>,
    pub version: i64,
    /// The tenant that owns it (the source's legacy tenant id).
    pub tenant: i64,
    /// Digest over what decides: the rules in order, their lists, the bounds.
    pub decides_hash: String,
    /// The generation it was approved in.
    pub generation: String,
}

/// Reference lists by id; membership is exact, as in the contract's vectors.
#[derive(Default)]
struct Lists(HashMap<u64, HashSet<String>>);

impl ListMembership for Lists {
    fn has_list(&self, list_id: u64) -> bool {
        self.0.contains_key(&list_id)
    }

    fn contains(&self, list_id: u64, value: &str) -> bool {
        self.0.get(&list_id).is_some_and(|set| set.contains(value))
    }
}

pub struct Decider {
    engine: Engine,
    lists: Lists,
    identity: Option<Identity>,
    variables: Vec<String>,
    /// How active conditions read each variable (upper case), as the engine
    /// reports it: a number goes to the engine as a number where no rule
    /// reads it as text.
    usage: HashMap<String, Usage>,
    /// Each rule's actions by its position, `{variable: value}`.
    actions: Vec<Map<String, Value>>,
}

impl Decider {
    /// Compiles `rule_set`; it may name only lists in `lists`.
    pub fn new(rule_set: RuleSet, lists: HashMap<u64, HashSet<String>>) -> Result<Self, String> {
        let actions = (rule_set.rules.iter())
            .map(|rule| {
                (rule.actions.iter())
                    .map(|a| {
                        (
                            a.variable.clone(),
                            a.value.clone().map_or(Value::Null, Value::String),
                        )
                    })
                    .collect()
            })
            .collect();
        let engine = Engine::new(rule_set, Limits::default()).map_err(|e| e.to_string())?;
        let usage: HashMap<String, Usage> = engine
            .variables()
            .map(|(name, usage)| (name.to_owned(), usage))
            .collect();
        let mut variables: Vec<String> = usage.keys().cloned().collect();
        variables.sort();
        Ok(Self {
            engine,
            lists: Lists(lists),
            identity: None,
            variables,
            usage,
            actions,
        })
    }

    /// The input variables the rules read: every condition's variable of an
    /// active rule, in upper case as the engine compares them, sorted. Other
    /// inputs never change a decision.
    #[must_use]
    pub fn variables(&self) -> &[String] {
        &self.variables
    }

    /// The same rules, named by their source; `decide` reports the identity.
    #[must_use]
    pub fn with_identity(mut self, identity: Identity) -> Self {
        self.identity = Some(identity);
        self
    }

    /// Runs the rules once on `inputs` (an object by technical name).
    /// Output: `{outputs, fired, unevaluable}`. `outputs` are the acting rule's
    /// actions and the score totals by variable (text, as the rules write
    /// them); `fired` every firing rule in order (`number`, `name`, `points`);
    /// `unevaluable` the variables a condition read that the inputs lack.
    /// With an identity also `ruleSet`: `{id, name, version, tenant,
    /// decidesHash, generation}`.
    pub fn decide(&self, inputs: &Value) -> Result<Value, String> {
        self.decide_with(inputs, false)
    }

    /// As `decide`; with `fired_actions` each fired rule also has its
    /// `actions` (`{variable: value}`), what it would set if it acted.
    pub fn decide_with(&self, inputs: &Value, fired_actions: bool) -> Result<Value, String> {
        let entries = values::entries(inputs, &self.usage)?;
        let transaction = self
            .engine
            .transaction_values(entries)
            .map_err(|e| e.to_string())?;
        let outcome = self
            .engine
            .evaluate(&transaction, &self.lists)
            .map_err(|e| e.to_string())?;
        let mut output = output(outcome, fired_actions.then_some(&self.actions[..]));
        if let Some(identity) = self.identity() {
            output["ruleSet"] = identity;
        }
        Ok(output)
    }

    /// `{id, name, version, tenant, decidesHash, generation}` of a sourced
    /// rule set.
    #[must_use]
    pub fn identity(&self) -> Option<Value> {
        self.identity.as_ref().map(|id| {
            json!({
                "id": id.id, "name": id.name, "version": id.version, "tenant": id.tenant,
                "decidesHash": id.decides_hash, "generation": id.generation,
            })
        })
    }
}

fn output(outcome: Outcome, actions: Option<&[Map<String, Value>]>) -> Value {
    let outputs: Map<String, Value> = outcome
        .outputs
        .into_iter()
        .map(|o| (o.variable, o.value.map_or(Value::Null, Value::String)))
        .collect();
    let fired: Vec<Value> = outcome
        .traces
        .into_iter()
        .filter(|t| t.code == TraceCode::Fired)
        .map(|t| {
            // A rule may add to the same variable more than once.
            let mut points = BTreeMap::<String, i64>::new();
            for c in t.score_contributions {
                *points.entry(c.variable).or_default() += c.points;
            }
            let mut fired = json!({"number": t.rule_number, "name": t.name, "points": points});
            if let Some(actions) = actions {
                fired["actions"] =
                    Value::Object(actions.get(t.ordinal).cloned().unwrap_or_default());
            }
            fired
        })
        .collect();
    json!({"outputs": outputs, "fired": fired, "unevaluable": outcome.unevaluable})
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::Decider;

    /// Conditions of active rules only, case-insensitive, sorted once.
    #[test]
    fn variables_are_what_active_conditions_read() {
        let condition = |name: &str| {
            json!({"variable": name, "matches_when_absent": false,
                   "expression": {"kind": "compare", "operator": "IS_NOT_EMPTY_TEXT",
                                  "value": {"kind": "none"}}})
        };
        let rule = |active: bool, names: &[&str]| {
            let conditions: Vec<_> = names.iter().map(|n| condition(n)).collect();
            json!({"name": null, "number": null, "active": active, "conditions": conditions,
                   "actions": [{"variable": "DECISION", "value": "review"}],
                   "scores": [{"variable": "RISK", "points": 1}]})
        };
        let rule_set = json!({"schema_version": 1, "rules": [
            rule(true, &["zone", "Amount"]), rule(false, &["unused"]), rule(true, &["ZONE"]),
        ]});
        let decider = Decider::new(serde_json::from_value(rule_set).unwrap(), HashMap::new());
        assert_eq!(decider.unwrap().variables(), ["AMOUNT", "ZONE"]);
    }

    /// With `fired_actions` every fired rule names what it sets, also the
    /// ones that do not act (the first firing rule acts).
    #[test]
    fn fired_rules_can_carry_their_actions() {
        let rule = |number: i32, value: &str| {
            json!({"name": format!("r{number}"), "number": number, "active": true, "conditions": [],
                   "actions": [{"variable": "CODE", "value": value}, {"variable": "HINT", "value": null}],
                   "scores": []})
        };
        let rule_set = json!({"schema_version": 1, "rules": [rule(7, "2"), rule(9, "0")]});
        let decider =
            Decider::new(serde_json::from_value(rule_set).unwrap(), HashMap::new()).unwrap();
        let plain = decider.decide(&json!({})).unwrap();
        assert_eq!(
            plain["fired"][1],
            json!({"number": 9, "name": "r9", "points": {}})
        );
        let with = decider.decide_with(&json!({}), true).unwrap();
        assert_eq!(with["outputs"], json!({"CODE": "2", "HINT": null}));
        let actions: Vec<_> = (with["fired"].as_array().unwrap().iter())
            .map(|f| f["actions"].clone())
            .collect();
        assert_eq!(
            actions,
            [
                json!({"CODE": "2", "HINT": null}),
                json!({"CODE": "0", "HINT": null})
            ]
        );
    }
}
