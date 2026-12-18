//! What the source offers to nodes: rule sets, tenants, lists and the
//! per-tenant configuration, each from its last verified generation.

use std::sync::Arc;

use decyra_module_lists::{ListIndex, ListSource};
use decyra_module_rules::{Decider, Effective, RuleSource};
use decyra_module_tenants::{ConfigLookup, Lookup, TenantConfigSource, TenantSource};

use crate::source::Source;

impl RuleSource for Source {
    fn decider(&self, name: &str, tenant: &str) -> Result<Arc<Decider>, String> {
        let current = self.rules.load();
        let generation = current.as_ref().ok_or("no verified rule generation yet")?;
        generation.decider(name, tenant)
    }

    fn effective(&self, template: &str, tenant: &str) -> Result<Effective, String> {
        let current = self.rules.load();
        let generation = current.as_ref().ok_or("no verified rule generation yet")?;
        generation.effective(template, tenant)
    }
}

impl TenantSource for Source {
    fn lookup(&self, alias: &str) -> Result<Lookup, String> {
        let current = self.tenants.load();
        let table = current
            .as_ref()
            .ok_or("no verified tenant generation yet")?;
        let mut lookup = table.lookup(alias);
        if let Some(tree) = self.tree.load().as_ref() {
            lookup.origins = tree.origins.get(alias).cloned();
            let tenant = lookup.row.as_ref().map(|r| r.tenant.as_str());
            lookup.ancestors = tenant.and_then(|t| tree.ancestors.get(t).cloned());
        }
        Ok(lookup)
    }

    fn knows_tree(&self) -> bool {
        self.pull.contains(&crate::source::Content::Tree)
    }

    fn generation(&self) -> Option<Arc<str>> {
        let current = self.tenants.load();
        current.as_ref().map(|t| Arc::clone(&t.generation))
    }

    fn aliases(&self) -> Result<Vec<String>, String> {
        let current = self.tenants.load();
        let table = current
            .as_ref()
            .ok_or("no verified tenant generation yet")?;
        Ok(table.aliases())
    }

    fn properties(&self) -> Vec<(String, bool)> {
        let current = self.tenants.load();
        current
            .as_ref()
            .map_or_else(Vec::new, |t| t.properties.clone())
    }
}

impl ListSource for Source {
    fn current(&self) -> Result<Arc<ListIndex>, String> {
        self.lists
            .load_full()
            .ok_or_else(|| "no verified list generation yet".to_owned())
    }
}

impl TenantConfigSource for Source {
    fn tenant_config(&self, tenant: &str) -> Result<ConfigLookup, String> {
        let current = self.config.load();
        let table = (current.as_ref()).ok_or("no verified tenant configuration yet")?;
        Ok(table.lookup(tenant))
    }
}
