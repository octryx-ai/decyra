//! What the datasource holds: the last verified generation of each content
//! it pulls (rules, tenants, lists, tree, tenant configuration). A newer
//! generation replaces it only after every check passed; a failure keeps
//! the last verified one. Each content is taken whole, on its own: the
//! producer serves every document with its own generation and signature,
//! so there is no generation across documents to wait for. Every check is
//! reported to `generations` (verified, also unchanged, or failed).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use arc_swap::ArcSwapOption;
use decyra_module_lists::ListIndex;
use decyra_sdk::Generations;
use serde::Deserialize;
use serde_json::Value;
use tracing::info;

use crate::client::Client;
use crate::config::ConfigTable;
use crate::contract::Contract;
use crate::generation::Generation;
use crate::tenants::TenantTable;
use crate::{effective, lists, manifest, signature, snapshot, tenants};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Content {
    /// Approved rule sets (rule wire v2).
    Rules,
    /// Tenants by alias with resolved properties.
    Tenants,
    /// Block, allow and risk list entries.
    Lists,
    /// The tenant tree: where each tenant value comes from (with `tenants`).
    Tree,
    /// A signed per-tenant configuration document (`contract.tenantConfig`).
    #[serde(rename = "tenantConfig")]
    TenantConfig,
}

impl Content {
    /// Its name in series and `meta.sources`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Tenants => "tenants",
            Self::Lists => "lists",
            Self::Tree => "tree",
            Self::TenantConfig => "tenantConfig",
        }
    }

    /// The file name in an exported folder.
    pub fn file(self) -> &'static str {
        match self {
            Self::Rules => "rules.json",
            Self::Tenants => "tenant-enrichment.json",
            Self::Lists => "lists.json",
            Self::Tree => "tenants.json",
            Self::TenantConfig => "tenant-config.json",
        }
    }
}

/// A content without its contract part (refused when connecting).
const UNDECLARED: &str = "contract_not_declared";

pub(crate) struct Source {
    pub client: Option<Client>,
    pub keys: BTreeMap<String, String>,
    /// Checked against `pull` when the datasource connects.
    contract: Contract,
    pub pull: Vec<Content>,
    /// The datasource's name (labels of its series).
    pub name: String,
    /// A scoped client's tenants (`tenantScope`).
    pub scope: Option<Vec<String>>,
    /// The lists the bundle assigns to this source (`ListUse`), unique and
    /// sorted; only these are asked for. `None`: every list.
    pub list_filter: Option<Vec<String>>,
    /// Key rules of the delivered lists (`listKeys`).
    pub list_keys: decyra_module_lists::policy::KeyPolicy,
    pub(crate) rules: ArcSwapOption<Generation>,
    pub(crate) tenants: ArcSwapOption<TenantTable>,
    pub(crate) lists: ArcSwapOption<ListIndex>,
    pub(crate) tree: ArcSwapOption<crate::tree::Tree>,
    pub(crate) config: ArcSwapOption<ConfigTable>,
    pub generations: Arc<Generations>,
    etags: Mutex<HashMap<Content, String>>,
}

impl Source {
    pub fn new(
        client: Option<Client>,
        keys: BTreeMap<String, String>,
        contract: Contract,
        pull: Vec<Content>,
    ) -> Self {
        Self {
            client,
            keys,
            contract,
            pull,
            name: String::new(),
            scope: None,
            list_filter: None,
            list_keys: decyra_module_lists::policy::KeyPolicy::default(),
            rules: ArcSwapOption::empty(),
            tenants: ArcSwapOption::empty(),
            lists: ArcSwapOption::empty(),
            tree: ArcSwapOption::empty(),
            config: ArcSwapOption::empty(),
            generations: Arc::default(),
            etags: Mutex::default(),
        }
    }

    /// Verifies `body` as `content` and makes it the current generation;
    /// the check is reported either way.
    pub fn accept(&self, content: Content, body: &[u8]) -> Result<(), String> {
        let verified = self.verify(content, body);
        match &verified {
            Ok(id) => self.generations.verified(content.name(), id),
            Err(_) => self.generations.failed(content.name()),
        }
        verified.map(|_| ())
    }

    /// Verifies and stores; the served generation's id.
    fn verify(&self, content: Content, body: &[u8]) -> Result<String, String> {
        match content {
            Content::Rules => self.accept_rules(body),
            Content::Tenants => {
                let contract = self.contract.tenants.as_ref().ok_or(UNDECLARED)?;
                let table = tenants::verify(body, &self.keys, contract)?;
                let id = table.generation.to_string();
                if self.tenants.load().as_ref().map(|t| &t.generation) != Some(&table.generation) {
                    info!(generation = %id, "tenant generation verified and active");
                    self.tenants.store(Some(Arc::new(table)));
                }
                Ok(id)
            }
            Content::Tree => {
                let contract = self.contract.tree.as_ref().ok_or(UNDECLARED)?;
                let tree = crate::tree::verify(body, contract)?;
                let id = tree.generation.clone();
                self.tree.store(Some(Arc::new(tree)));
                Ok(id)
            }
            Content::Lists => {
                let contract = self.contract.lists.as_ref().ok_or(UNDECLARED)?;
                let filter = self.list_filter.as_deref();
                let index = lists::verify(body, &self.keys, contract, filter)?
                    .with_keys(self.list_keys.clone());
                let id = index.generation.clone();
                if self.lists.load().as_ref().map(|l| &l.generation) != Some(&index.generation) {
                    info!(generation = %id, "list generation verified and active");
                    self.lists.store(Some(Arc::new(index)));
                }
                Ok(id)
            }
            Content::TenantConfig => self.accept_config(body),
        }
    }

    fn accept_config(&self, body: &[u8]) -> Result<String, String> {
        let contract = self.contract.tenant_config.as_ref().ok_or(UNDECLARED)?;
        let scope = self.scope.as_deref();
        let table = crate::config::verify(body, &self.keys, contract, scope)?;
        let id = table.generation.to_string();
        if self.config.load().as_ref().map(|c| &c.generation) != Some(&table.generation) {
            info!(generation = %id, "tenant configuration verified and active");
            self.config.store(Some(Arc::new(table)));
        }
        Ok(id)
    }

    fn accept_rules(&self, body: &[u8]) -> Result<String, String> {
        let document: Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
        let manifest = manifest::at(&document, "manifest").unwrap_or(&Value::Null);
        let heads = manifest::at(&document, "heads").and_then(Value::as_array);
        let contract = self.contract.rules.as_ref().ok_or(UNDECLARED)?;
        let heads: &[Value] = heads.map_or(&[], Vec::as_slice);
        signature::verify(manifest, heads, &self.keys, &contract.signature_domain)?;
        let verified = snapshot::verify(&document, contract)?;
        let mapping = effective::verify(&document, contract, &verified.heads)?;
        let current = self.rules.load();
        let digest = mapping.as_ref().map(|m| m.digest.clone());
        let id = verified.generation.clone();
        match current.as_ref() {
            Some(g) if g.digest == verified.generation => {
                // The mapping may move alone (a tenant under another parent).
                if g.effective_digest() != digest.as_deref() {
                    info!(effective = ?digest, "rule set mapping verified and active");
                    self.rules.store(Some(Arc::new(g.remapped(mapping))));
                }
            }
            _ => {
                let generation = Generation::build(verified, mapping)?;
                info!(generation = %generation.digest, "rule generation verified and active");
                self.rules.store(Some(Arc::new(generation)));
            }
        }
        Ok(id)
    }

    /// Where the runtime port serves `content`; the lists only those
    /// assigned, when the bundle assigns some.
    pub(crate) fn path(&self, content: Content) -> Result<String, String> {
        Ok(match content {
            Content::Rules => "/api/rule-manager/runtime/v2/snapshot".into(),
            Content::Tenants => "/api/runtime/tenant-enrichment/v1/snapshot".into(),
            Content::Lists => {
                let filter = self.list_filter.as_deref();
                let query = filter.map_or_default(crate::list_filter::query);
                format!("/api/runtime/lists/v1/snapshot{query}")
            }
            Content::Tree => "/api/runtime/tenants/v1/snapshot".into(),
            Content::TenantConfig => {
                let contract = self.contract.tenant_config.as_ref().ok_or(UNDECLARED)?;
                contract.path.clone()
            }
        })
    }

    /// Fetches and verifies a newer generation of every pulled content.
    /// Each content keeps its last verified generation on failure; the
    /// errors are reported together.
    pub async fn refresh(&self) -> Result<(), String> {
        self.refresh_of(&self.pull).await
    }

    /// As `refresh`, for `contents` only.
    pub async fn refresh_of(&self, contents: &[Content]) -> Result<(), String> {
        let Some(client) = &self.client else {
            return Ok(());
        };
        let mut errors = Vec::new();
        for &content in contents {
            if let Err(error) = self.refresh_one(client, content).await {
                self.generations.failed(content.name());
                errors.push(format!("{}: {error}", content.name()).to_lowercase());
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// One content; unchanged confirms the served generation.
    async fn refresh_one(&self, client: &Client, content: Content) -> Result<(), String> {
        let etag = self.etag(content);
        let path = self.path(content)?;
        let operation = format!("snapshot:{}", content.name());
        let code = |e: &String| crate::client::code(e);
        let fetched = client.snapshot(&path, etag.as_deref());
        match decyra_sdk::ops::timed(&self.name, &operation, code, fetched).await? {
            None => self.generations.confirmed(content.name()),
            Some((body, etag)) => {
                let id = self.verify(content, &body)?;
                self.generations.verified(content.name(), &id);
                let mut etags = self.etags.lock().unwrap_or_else(PoisonError::into_inner);
                match etag {
                    Some(etag) => etags.insert(content, etag),
                    None => etags.remove(&content),
                };
            }
        }
        Ok(())
    }

    fn etag(&self, content: Content) -> Option<String> {
        let etags = self.etags.lock().unwrap_or_else(PoisonError::into_inner);
        etags.get(&content).cloned()
    }
}
