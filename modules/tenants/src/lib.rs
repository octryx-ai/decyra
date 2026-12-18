//! Module `tenants`: node `resolve_tenant` finds the tenant behind the alias
//! an event names (e.g. an issuer id) in a datasource that offers a
//! `TenantSource`, with every property already resolved. An unknown or
//! withheld alias fails the node: deciding on invented values is worse than
//! the pipeline's fallback.
//!
//! For jobs: `resolve_tenant` with `by: tenant` finds a tenant by its key,
//! and `list_tenants` lists tenants (optionally those with a property), each
//! as a whole over its aliases (`view`). `Selection` lists them for other
//! modules too (e.g. a schedule per tenant).
//!
//! Node `tenant_config` reads a tenant's entry of a signed per-tenant
//! configuration document (`config`).

mod config;
mod row;
mod view;

use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Registry, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::Value;

pub use config::{ConfigEntry, ConfigLookup, TenantConfigSource};
pub use row::{Ancestor, Lookup, Origin, TenantRow, TenantSource, TenantValue};

decyra_sdk::register!("tenants", register);

fn register(registry: &mut Registry) {
    registry.node(ResolveType);
    registry.node(ListType);
    registry.node(config::ConfigType);
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum By {
    /// The alias an event names (default).
    #[default]
    Alias,
    /// The tenant key, e.g. in a job per tenant.
    Tenant,
}

struct ResolveType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ResolveConfig {
    /// Datasource that delivers tenants, e.g. the authoring system.
    source: String,
    /// The alias the event names (a template), e.g. `${event.tenant_alias}`;
    /// with `by: tenant` the tenant key, e.g. `${meta.tenant}`.
    alias: Value,
    /// What `alias` holds: `alias` (the alias an event names, the default) or `tenant` (the tenant
    /// key, e.g. in a job per tenant).
    #[serde(default)]
    by: By,
}

struct ResolveNode {
    source: Arc<dyn TenantSource>,
    alias: Template,
    by: By,
    views: view::Cached,
}

impl NodeType for ResolveType {
    fn kind(&self) -> &'static str {
        "resolve_tenant"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ResolveConfig>()
    }

    fn outputs(&self, config: &Config, cx: &OutputsCx<'_>) -> Vec<Variable> {
        let mut outputs = vec![
            Variable::new("tenant", "text"),
            Variable::new("reference", "text"),
            Variable::new("legacyId", "integer"),
            Variable::new("name", "text"),
        ];
        let config = parse_config::<ResolveConfig>(config).ok();
        let source = config.as_ref().and_then(|c| {
            cx.connections
                .get(&c.source)?
                .native::<Arc<dyn TenantSource>>()
        });
        // A tenant by its key is a view over its aliases, without the tree.
        let by_alias = config.is_some_and(|c| c.by == By::Alias);
        if by_alias && source.as_ref().is_some_and(|s| s.knows_tree()) {
            outputs.push(Variable::new("ancestors", "list"));
            outputs.push(Variable::new("depth", "integer"));
        }
        for (key, many) in source.map_or_else(Vec::new, |s| s.properties()) {
            outputs.push(Variable::new(
                format!("values.{key}"),
                if many { "list" } else { "text" },
            ));
            outputs.push(Variable::new(format!("states.{key}"), "text"));
        }
        outputs
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ResolveConfig = parse_config(config)?;
        let source = cx
            .connection(&config.source)?
            .native::<Arc<dyn TenantSource>>()
            .ok_or_else(|| format!("datasource '{}' delivers no tenants", config.source))?;
        Ok(Box::new(ResolveNode {
            source: Arc::clone(&source),
            alias: cx.template(&config.alias)?,
            by: config.by,
            views: view::Cached::default(),
        }))
    }
}

#[async_trait]
impl Node for ResolveNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let alias = match ev.template(&self.alias)? {
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            other => return Err(format!("alias must be text or a number, got {other}")),
        };
        if self.by == By::Tenant {
            let tenants = self.views.get(self.source.as_ref())?;
            return (tenants.get(&alias).cloned())
                .ok_or_else(|| format!("unknown tenant '{alias}'"));
        }
        let lookup = self.source.lookup(&alias)?;
        let row = lookup
            .row
            .ok_or_else(|| format!("unknown tenant alias '{alias}'"))?;
        if let Some(reason) = &row.withheld {
            return Err(format!("tenant alias '{alias}' is withheld: {reason}"));
        }
        Ok(row.to_json(
            &lookup.generation,
            lookup.origins.as_deref(),
            lookup.ancestors.as_deref(),
        ))
    }
}

struct ListType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ListConfig {
    /// Datasource that delivers tenants.
    source: String,
    /// Only tenants whose own (or inherited) value of this property is set.
    has: Option<String>,
    /// With `has`: only this value (text), or lists containing it.
    equals: Option<Value>,
}

struct ListNode {
    selection: Selection,
    equals: Option<Template>,
}

/// The tenants a source knows now, each as a whole over its aliases,
/// optionally only those whose value of property `has` is set (and equals,
/// or as a list contains, a given value). Built once per generation.
pub struct Selection {
    source: Arc<dyn TenantSource>,
    has: Option<String>,
    views: view::Cached,
}

impl Selection {
    pub fn new(source: Arc<dyn TenantSource>, has: Option<String>) -> Self {
        Self {
            source,
            has,
            views: view::Cached::default(),
        }
    }

    /// The selected tenants by key; `equals` needs `has`.
    pub fn tenants(&self, equals: Option<&Value>) -> Result<Vec<Value>, String> {
        let views = self.views.get(self.source.as_ref())?;
        let wanted = |tenant: &&Value| {
            let Some(key) = &self.has else { return true };
            let value = &tenant["values"][key.as_str()];
            match (equals, value) {
                (_, Value::Null) => false,
                (None, _) => true,
                (Some(want), Value::Array(items)) => items.contains(want),
                (Some(want), value) => value == want,
            }
        };
        Ok(views.values().filter(wanted).cloned().collect())
    }
}

impl NodeType for ListType {
    fn kind(&self) -> &'static str {
        "list_tenants"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ListConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![Variable::new("", "list")]
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ListConfig = parse_config(config)?;
        if config.equals.is_some() && config.has.is_none() {
            return Err("equals needs has".into());
        }
        let source = cx
            .connection(&config.source)?
            .native::<Arc<dyn TenantSource>>()
            .ok_or_else(|| format!("datasource '{}' delivers no tenants", config.source))?;
        Ok(Box::new(ListNode {
            selection: Selection::new(Arc::clone(&source), config.has),
            equals: config.equals.as_ref().map(|e| cx.template(e)).transpose()?,
        }))
    }
}

#[async_trait]
impl Node for ListNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let equals = self.equals.as_ref().map(|e| ev.template(e)).transpose()?;
        self.selection.tenants(equals.as_ref()).map(Value::Array)
    }
}
