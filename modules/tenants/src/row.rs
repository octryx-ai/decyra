//! A tenant as seen through one alias: identifiers and every property
//! already resolved through the tenant tree.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};

/// A resolved property. Absent from the row means nothing is known and a
/// default may apply; `Empty` means explicitly nothing, no default.
#[derive(Debug, Clone, PartialEq)]
pub enum TenantValue {
    Empty,
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TenantRow {
    pub alias: String,
    /// Why the alias cannot be attributed to a tenant (e.g. ambiguous);
    /// such a row carries no tenant and no values.
    pub withheld: Option<String>,
    pub tenant: String,
    /// The tenant that partitions business data, if any.
    pub reference: Option<String>,
    pub legacy_id: Option<i64>,
    pub name: String,
    pub values: BTreeMap<String, TenantValue>,
}

/// Where a resolved value comes from: `alias` (the alias itself), `tenant`
/// (its tenant) or `ancestor` (a tenant above), and who holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub level: &'static str,
    pub holder: String,
}

impl Origin {
    pub fn new(level: &'static str, holder: &str) -> Self {
        Self {
            level,
            holder: holder.to_owned(),
        }
    }
}

/// A tenant above the resolved one in the tenant tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ancestor {
    pub tenant: String,
    pub reference: Option<String>,
    pub legacy_id: Option<i64>,
    pub name: String,
}

/// One answer of a source: the row (if the alias is known), the
/// generation it comes from (for the trace) and, when the source knows the
/// tenant tree, where each value comes from and the tenant's ancestors
/// from the root down (without the tenant itself).
pub struct Lookup {
    pub generation: Arc<str>,
    pub row: Option<Arc<TenantRow>>,
    pub origins: Option<Arc<BTreeMap<String, Origin>>>,
    pub ancestors: Option<Arc<[Ancestor]>>,
}

/// Delivers tenant rows by alias, e.g. from an authoring system.
pub trait TenantSource: Send + Sync {
    /// Fails while the source has no verified generation.
    fn lookup(&self, alias: &str) -> Result<Lookup, String>;

    /// The properties a row may carry: key and whether it holds several
    /// values. For the variable catalog.
    fn properties(&self) -> Vec<(String, bool)> {
        Vec::new()
    }

    /// Whether lookups carry the tenant tree (origins and ancestors). For
    /// the variable catalog.
    fn knows_tree(&self) -> bool {
        false
    }

    /// Every alias of the current generation (for views per tenant).
    fn aliases(&self) -> Result<Vec<String>, String> {
        Err("this source cannot list its tenants".into())
    }

    /// The current generation, if the source knows it: views per tenant
    /// are then built once per generation instead of per call.
    fn generation(&self) -> Option<Arc<str>> {
        None
    }
}

impl TenantRow {
    /// The node output: `values` (text, list or `null` for empty), `states`
    /// (`set` or `empty`) and, when known, `origins` (`{level, holder}`);
    /// absent properties appear in none of them. With `ancestors` also
    /// `ancestors` (root first) and `depth` (the root is 1).
    pub fn to_json(
        &self,
        generation: &str,
        origins: Option<&BTreeMap<String, Origin>>,
        ancestors: Option<&[Ancestor]>,
    ) -> Value {
        let mut values = Map::new();
        let mut states = Map::new();
        for (key, value) in &self.values {
            let (state, value) = match value {
                TenantValue::Empty => ("empty", Value::Null),
                TenantValue::One(v) => ("set", json!(v)),
                TenantValue::Many(v) => ("set", json!(v)),
            };
            values.insert(key.clone(), value);
            states.insert(key.clone(), json!(state));
        }
        let origins: Option<Map<String, Value>> = origins.map(|o| {
            (o.iter())
                .filter(|(key, _)| self.values.contains_key(*key))
                .map(|(key, o)| (key.clone(), json!({"level": o.level, "holder": o.holder})))
                .collect()
        });
        let mut out = json!({
            "origins": origins,
            "alias": self.alias,
            "tenant": self.tenant,
            "reference": self.reference,
            "legacyId": self.legacy_id,
            "name": self.name,
            "values": values,
            "states": states,
            "generation": generation,
        });
        if let (Some(ancestors), Some(object)) = (ancestors, out.as_object_mut()) {
            let list: Vec<Value> = ancestors.iter().map(Ancestor::to_json).collect();
            object.insert("depth".into(), json!(list.len() + 1));
            object.insert("ancestors".into(), Value::Array(list));
        }
        out
    }
}

impl Ancestor {
    fn to_json(&self) -> Value {
        json!({
            "tenant": self.tenant,
            "reference": self.reference,
            "legacyId": self.legacy_id,
            "name": self.name,
        })
    }
}
