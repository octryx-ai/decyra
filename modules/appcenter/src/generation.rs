//! A verified generation compiled for evaluation: every approved rule set by
//! id, and by name and tenant; with the verified template mapping, the rule
//! set each tenant runs per template. A generation is taken whole or not at
//! all; a new mapping for the same rule sets keeps them compiled.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use canonical_rule_engine::{RuleSet, SCHEMA_VERSION, ScoreBounds};
use decyra_module_rules::{Decider, Effective, Identity};

use crate::canonical;
use crate::effective::Mapping;
use crate::snapshot::{Verified, VerifiedHead};

pub(crate) struct Generation {
    pub digest: String,
    sets: Arc<RuleSets>,
    /// Which rule set each tenant runs per template, when the bundle reads it.
    effective: Option<Mapping>,
}

struct RuleSets {
    /// By rule set id: the tenant it is approved for (id as text) and its rules.
    by_id: HashMap<i64, (String, Arc<Decider>)>,
    /// By (rule set name, tenant id as text); two heads with the same name
    /// for one tenant are ambiguous and decide nothing.
    by_name: HashMap<(String, String), Option<Arc<Decider>>>,
}

impl Generation {
    /// Compiles every head; one rule set that does not compile rejects all.
    pub fn build(verified: Verified, effective: Option<Mapping>) -> Result<Self, String> {
        let digest = verified.generation;
        let mut by_id = HashMap::new();
        let mut by_name = HashMap::new();
        for head in verified.heads {
            let (id, tenant, name) = (head.id, head.tenant.to_string(), head.name.clone());
            let decider = compile(head, &digest).map_err(|e| format!("rule set {id}: {e}"))?;
            let decider = Arc::new(decider);
            if let Some(name) = name {
                by_name
                    .entry((name, tenant.clone()))
                    .and_modify(|d| *d = None)
                    .or_insert_with(|| Some(Arc::clone(&decider)));
            }
            by_id.insert(id, (tenant, decider));
        }
        let sets = Arc::new(RuleSets { by_id, by_name });
        Ok(Self {
            digest,
            sets,
            effective,
        })
    }

    /// The same rule sets with another verified mapping.
    pub fn remapped(&self, effective: Option<Mapping>) -> Self {
        Self {
            digest: self.digest.clone(),
            sets: Arc::clone(&self.sets),
            effective,
        }
    }

    pub fn effective_digest(&self) -> Option<&str> {
        self.effective.as_ref().map(|m| m.digest.as_str())
    }

    /// The rule set `tenant` (its key in the mapping) runs for `template`.
    pub fn effective(&self, template: &str, tenant: &str) -> Result<Effective, String> {
        let mapping = self.effective.as_ref().ok_or(
            "no template mapping: declare contract.rules.effectiveHashPrefix to pick by template",
        )?;
        let entry = mapping
            .get(tenant, template)
            .ok_or_else(|| format!("tenant {tenant} runs no rule set for template '{template}'"))?;
        let (_, decider) = self
            .sets
            .by_id
            .get(&entry.rule_set)
            .ok_or("unknown_effective_rule_set")?;
        Ok(Effective {
            decider: Arc::clone(decider),
            template: entry.template.clone(),
            inherited_from: entry.inherited_from.clone(),
        })
    }

    /// The rule set of `tenant` that `wanted` names: a name of the tenant
    /// first, else a rule set id, which must be approved for this tenant.
    pub fn decider(&self, wanted: &str, tenant: &str) -> Result<Arc<Decider>, String> {
        let RuleSets { by_id, by_name } = self.sets.as_ref();
        match by_name.get(&(wanted.to_owned(), tenant.to_owned())) {
            Some(Some(decider)) => return Ok(Arc::clone(decider)),
            Some(None) => {
                return Err(format!(
                    "tenant {tenant} has more than one rule set '{wanted}'"
                ));
            }
            None => {}
        }
        let by_id = wanted.parse::<i64>().ok().and_then(|id| by_id.get(&id));
        match by_id {
            Some((owner, decider)) if owner == tenant => Ok(Arc::clone(decider)),
            Some((owner, _)) => Err(format!(
                "rule set {wanted} is approved for tenant {owner}, not {tenant}"
            )),
            None if by_name.keys().any(|(name, _)| name == wanted) => Err(format!(
                "tenant {tenant} has no approved rule set '{wanted}'"
            )),
            None => Err(format!(
                "rule set '{wanted}' is neither a name nor an id of generation {}",
                &self.digest[..self.digest.len().min(12)]
            )),
        }
    }
}

fn compile(head: VerifiedHead, generation: &str) -> Result<Decider, String> {
    let rules = head
        .rules
        .iter()
        .map(|content| canonical::rule(content))
        .collect::<Result<_, _>>()?;
    let score_bounds: BTreeMap<String, ScoreBounds> = head
        .bounds
        .into_iter()
        .map(|(name, (min, max))| (name, ScoreBounds { min, max }))
        .collect();
    let mut lists = HashMap::new();
    for (id, values) in head.lists {
        let id = u64::try_from(id).map_err(|_| format!("list id {id} is negative"))?;
        lists.insert(id, values.into_iter().collect::<HashSet<_>>());
    }
    let rule_set = RuleSet {
        schema_version: SCHEMA_VERSION,
        rules,
        score_bounds,
    };
    let identity = Identity {
        id: head.id,
        name: head.name,
        version: i64::from(head.version),
        tenant: head.tenant,
        decides_hash: head.decides,
        generation: generation.to_owned(),
    };
    Ok(Decider::new(rule_set, lists)?.with_identity(identity))
}
