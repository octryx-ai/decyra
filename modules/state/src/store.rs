//! Resolving the store a node works on, and the optional write condition.

use std::sync::Arc;

use decyra_sdk::{CompileCx, Condition, Eval, StateStore, StoreCapabilities, Template};
use serde::Deserialize;
use serde_json::Value;

/// The `StateStore` of datasource `name`.
pub fn store(cx: &CompileCx, name: &str) -> Result<Arc<dyn StateStore>, String> {
    cx.connection(name)?
        .state
        .clone()
        .ok_or_else(|| format!("Datasource '{name}' does not offer state operations"))
}

/// Rejects uses the store cannot honour, before anything runs.
pub fn require(
    store: &dyn StateStore,
    need: impl Fn(StoreCapabilities) -> bool,
    what: &str,
) -> Result<(), String> {
    if need(store.capabilities()) {
        Ok(())
    } else {
        Err(format!("the datasource does not support {what}"))
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConditionConfig {
    Exists,
    NotExists,
    VersionIs(Value),
}

pub enum ConditionTemplate {
    Exists,
    NotExists,
    VersionIs(Template),
}

impl ConditionTemplate {
    pub fn compile(
        config: Option<&ConditionConfig>,
        store: &dyn StateStore,
        cx: &mut CompileCx,
    ) -> Result<Option<Self>, String> {
        Ok(match config {
            None => None,
            Some(ConditionConfig::Exists) => Some(Self::Exists),
            Some(ConditionConfig::NotExists) => Some(Self::NotExists),
            Some(ConditionConfig::VersionIs(value)) => {
                require(store, |c| c.versioned, "versionIs (no version field)")?;
                Some(Self::VersionIs(cx.template(value)?))
            }
        })
    }

    pub fn resolve(template: Option<&Self>, ev: &mut Eval) -> Result<Option<Condition>, String> {
        Ok(match template {
            None => None,
            Some(Self::Exists) => Some(Condition::Exists),
            Some(Self::NotExists) => Some(Condition::NotExists),
            Some(Self::VersionIs(t)) => {
                let version = ev.template(t)?.as_u64();
                Some(Condition::VersionIs(
                    version.ok_or("versionIs must be a non-negative integer")?,
                ))
            }
        })
    }
}
