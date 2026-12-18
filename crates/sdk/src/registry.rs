//! Modules register themselves at link time (`inventory`); the processor
//! only has to link the module crate.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use decyra_model::contract::Contract;
use serde_json::{Map, Value, json};

use crate::module::{
    BlockRuntime, ChangeCheck, DatasourceType, FieldType, NodeType, ScriptPackage, TriggerType,
};
use crate::provider::BlockProvider;

/// Submitted once per module crate via [`crate::register!`].
pub struct Registration {
    pub module: &'static str,
    pub register: fn(&mut Registry),
}

inventory::collect!(Registration);

/// Registers a module: `register!("dynamodb", register);` with
/// `fn register(registry: &mut Registry) { registry.datasource(Dynamo); }`.
#[macro_export]
macro_rules! register {
    ($module:literal, $register:path) => {
        $crate::inventory::submit! {
            $crate::Registration { module: $module, register: $register }
        }
    };
}

#[derive(Default, Clone)]
pub struct Registry {
    modules: Vec<&'static str>,
    datasources: HashMap<&'static str, Arc<dyn DatasourceType>>,
    nodes: HashMap<&'static str, Arc<dyn NodeType>>,
    triggers: HashMap<&'static str, Arc<dyn TriggerType>>,
    packages: Vec<Arc<dyn ScriptPackage>>,
    fields: HashMap<&'static str, Arc<dyn FieldType>>,
    block_runtimes: HashMap<&'static str, Arc<dyn BlockRuntime>>,
    change_checks: HashMap<&'static str, Arc<dyn ChangeCheck>>,
    /// Loaders of blocks from outside the binary (plugins), by kind.
    providers: HashMap<&'static str, Arc<dyn BlockProvider>>,
    /// Blocks registered under their contract's name (e.g. from plugins).
    blocks: HashMap<String, (Contract, Arc<dyn NodeType>)>,
}

impl Registry {
    /// All modules linked into this binary.
    pub fn linked() -> Self {
        let mut registry = Self::default();
        for registration in inventory::iter::<Registration> {
            registry.modules.push(registration.module);
            (registration.register)(&mut registry);
        }
        registry.modules.sort_unstable();
        registry
    }

    pub fn datasource(&mut self, kind: impl DatasourceType + 'static) {
        self.datasources.insert(kind.kind(), Arc::new(kind));
    }

    pub fn node(&mut self, kind: impl NodeType + 'static) {
        self.nodes.insert(kind.kind(), Arc::new(kind));
    }

    /// A block with its contract, under the contract's name (which may be
    /// known only at runtime, e.g. a plugin's); it replaces a node type or
    /// block of the same name. `node.compile` gets the step's parameters and
    /// its inputs as templates.
    pub fn block(&mut self, contract: Contract, node: Arc<dyn NodeType>) {
        self.blocks.insert(contract.name.clone(), (contract, node));
    }

    /// The contract of the block or node type `kind`.
    pub fn contract(&self, kind: &str) -> Option<Contract> {
        match self.blocks.get(kind) {
            Some((contract, _)) => Some(contract.clone()),
            None => self.nodes.get(kind).map(|node| node.contract()),
        }
    }

    /// The contracts of every block and node type, by name.
    pub fn contracts(&self) -> Vec<Contract> {
        let mut all: Vec<Contract> = (self.nodes.iter())
            .filter(|(kind, _)| !self.blocks.contains_key(**kind))
            .map(|(_, node)| node.contract())
            .chain(self.blocks.values().map(|(contract, _)| contract.clone()))
            .collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    pub fn block_provider(&mut self, provider: impl BlockProvider + 'static) {
        self.providers.insert(provider.kind(), Arc::new(provider));
    }

    /// This registry with the blocks `bundle` brings (its plugins); the
    /// registry itself when it brings none.
    pub fn for_bundle(&self, bundle: &decyra_model::Bundle) -> Result<Cow<'_, Self>, String> {
        let mut provided = Vec::new();
        for provider in self.providers.values() {
            provided.extend(provider.blocks(bundle)?);
        }
        if provided.is_empty() {
            return Ok(Cow::Borrowed(self));
        }
        let mut registry = self.clone();
        for (contract, node) in provided {
            registry.block(contract, node);
        }
        Ok(Cow::Owned(registry))
    }

    /// What the providers may load, as one text that changes when that
    /// does (see [`BlockProvider::fingerprint`]).
    pub fn fingerprint(&self) -> String {
        let mut kinds: Vec<_> = self.providers.iter().collect();
        kinds.sort_by_key(|(kind, _)| **kind);
        (kinds.iter())
            .map(|(kind, provider)| format!("{kind}:{}", provider.fingerprint()))
            .collect::<Vec<_>>()
            .join(";")
    }

    pub fn trigger(&mut self, kind: impl TriggerType + 'static) {
        self.triggers.insert(kind.kind(), Arc::new(kind));
    }

    pub fn block_runtime(&mut self, runtime: impl BlockRuntime + 'static) {
        self.block_runtimes
            .insert(runtime.kind(), Arc::new(runtime));
    }

    /// The runtime for block code of `kind`, e.g. `wasm`.
    pub fn block_runtime_of(&self, kind: &str) -> Option<&Arc<dyn BlockRuntime>> {
        self.block_runtimes.get(kind)
    }

    pub fn change_check(&mut self, check: impl ChangeCheck + 'static) {
        self.change_checks.insert(check.kind(), Arc::new(check));
    }

    /// The check of `kind`'s files before a release, e.g. `profile`.
    pub fn change_check_of(&self, kind: &str) -> Option<&Arc<dyn ChangeCheck>> {
        self.change_checks.get(kind)
    }

    pub fn field_type(&mut self, kind: impl FieldType + 'static) {
        self.fields.insert(kind.kind(), Arc::new(kind));
    }

    /// A field type by name, e.g. for an input contract.
    pub fn field(&self, kind: &str) -> Option<&Arc<dyn FieldType>> {
        self.fields.get(kind)
    }

    /// All field types, for guessing the type of unknown fields.
    pub fn fields(&self) -> impl Iterator<Item = &Arc<dyn FieldType>> {
        self.fields.values()
    }

    pub fn script_package(&mut self, package: impl ScriptPackage + 'static) {
        self.packages.push(Arc::new(package));
    }

    /// Function packages every script and expression can use.
    pub fn script_packages(&self) -> &[Arc<dyn ScriptPackage>] {
        &self.packages
    }

    /// Config schemas of every registered type, by kind:
    /// `{datasources: {…}, nodes: {…}, triggers: {…}}`.
    pub fn schemas(&self) -> Value {
        fn by_kind<T: ?Sized>(
            types: &HashMap<&'static str, Arc<T>>,
            schema: impl Fn(&T) -> Value,
        ) -> Map<String, Value> {
            types
                .iter()
                .map(|(kind, t)| ((*kind).to_owned(), schema(t)))
                .collect()
        }
        json!({
            "datasources": by_kind(&self.datasources, DatasourceType::schema),
            "nodes": by_kind(&self.nodes, NodeType::schema),
            "triggers": by_kind(&self.triggers, TriggerType::schema),
            "fieldTypes": by_kind(&self.fields, |t| json!({"sensitive": t.sensitive()})),
            "contracts": self.contracts(),
        })
    }

    pub fn modules(&self) -> &[&'static str] {
        &self.modules
    }

    pub fn datasource_type(&self, kind: &str) -> Option<&Arc<dyn DatasourceType>> {
        self.datasources.get(kind)
    }

    pub fn node_type(&self, kind: &str) -> Option<&Arc<dyn NodeType>> {
        match self.blocks.get(kind) {
            Some((_, node)) => Some(node),
            None => self.nodes.get(kind),
        }
    }

    pub fn trigger_type(&self, kind: &str) -> Option<&Arc<dyn TriggerType>> {
        self.triggers.get(kind)
    }
}
