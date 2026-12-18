//! Module `appcenter`: datasource `appcenter` delivers what the authoring
//! system approved: rule sets (rule wire v2, with the rule set each tenant
//! runs per template when the bundle reads it) for node `rules`, tenants by
//! alias for node `resolve_tenant`, list entries for node `list_match`, a
//! signed per-tenant configuration document for node `tenant_config`.
//! Live it pulls from the runtime port and keeps refreshing; from `dir` it
//! reads the same documents exported into the bundle. Either way a
//! generation is used only after its signature and every digest check out;
//! until a newer one does, the last verified generation stays.

mod canonical;
mod client;
mod config;
mod contract;
mod effective;
mod frame;
mod generation;
mod list_filter;
mod lists;
mod manifest;
mod served;
mod signature;
mod snapshot;
mod source;
mod tenants;
mod tree;
mod wire;

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use decyra_module_lists::ListSource;
use decyra_module_rules::RuleSource;
use decyra_module_tenants::{TenantConfigSource, TenantSource};
use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use crate::client::Client;
use crate::source::{Content, Source};

decyra_sdk::register!("appcenter", register);

fn register(registry: &mut Registry) {
    registry.datasource(AppCenter);
}

struct AppCenter;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AppCenterConfig {
    /// Live: base URL of the runtime port, e.g. `https://host:8082/t/name`.
    url: Option<String>,
    /// Live: runtime service client (`client_credentials`).
    client_id: Option<String>,
    /// Live: its secret; give it as `${secret:name}`.
    client_secret: Option<String>,
    /// Instead of `url`: a bundle folder with the exported documents
    /// (`rules.json`, `tenant-enrichment.json`, `lists.json`).
    dir: Option<String>,
    /// What to deliver; `rules` by default.
    #[serde(default = "default_pull")]
    pull: Vec<Content>,
    /// The tenants a scoped runtime client sees, when its tenant
    /// configuration document is scoped (its generation digest covers them).
    tenant_scope: Option<Vec<String>>,
    /// Pinned Ed25519 public keys (hex) by key id; two during a rotation.
    signing_keys: BTreeMap<String, String>,
    /// The producer's signature domains and hash prefixes, per content.
    contract: contract::Contract,
    /// Live: how often to ask for newer generations.
    #[serde(default = "default_refresh")]
    refresh_seconds: u64,
    /// Live: how often to ask for newer lists, when they have a pace of
    /// their own (at least 5); `refreshSeconds` by default.
    lists_refresh_seconds: Option<u64>,
    /// Key rules of the delivered lists: formats by exact key type and the
    /// sensitive-key policy (on by default; given here it may only widen).
    #[serde(default)]
    list_keys: decyra_module_lists::policy::KeyPolicy,
    /// Live: budget per HTTP call.
    #[serde(default = "default_timeout")]
    timeout_millis: u64,
}

fn default_pull() -> Vec<Content> {
    vec![Content::Rules]
}

fn default_refresh() -> u64 {
    30
}

fn default_timeout() -> u64 {
    5_000
}

/// The shortest pace of the lists' own refresh.
const LISTS_REFRESH_MIN: u64 = 5;

/// Refreshes `contents` until the revision that holds the source is gone.
async fn keep_current(source: Weak<Source>, contents: Vec<Content>, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        let Some(source) = source.upgrade() else {
            return;
        };
        if let Err(error) = source.refresh_of(&contents).await {
            warn!(%error, "not refreshed, the last verified generation stays");
        }
    }
}

/// The source as configured, without any generation yet.
fn source(config: AppCenterConfig, client: Option<Client>, cx: &ConnectCx<'_>) -> Source {
    let (keys, contract) = (config.signing_keys, config.contract);
    let mut source = Source::new(client, keys, contract, config.pull);
    cx.datasource().clone_into(&mut source.name);
    source.scope = config.tenant_scope;
    source.list_filter = cx.assigned_lists().map(<[String]>::to_vec);
    source.list_keys = config.list_keys;
    source
}

/// Opens the source live or from the exported folder.
async fn open(config: AppCenterConfig, cx: &ConnectCx<'_>) -> Result<Arc<Source>, String> {
    match (config.url.clone(), config.dir.clone()) {
        (Some(url), None) => {
            let (Some(id), Some(secret)) = (&config.client_id, &config.client_secret) else {
                return Err("url needs clientId and clientSecret".into());
            };
            let timeout = Duration::from_millis(config.timeout_millis);
            let client = Client::new(&url, id, secret, timeout)?;
            let every = Duration::from_secs(config.refresh_seconds.max(1));
            let lists_every = config.lists_refresh_seconds.map(Duration::from_secs);
            let source = Arc::new(source(config, Some(client), cx));
            // Without a verified generation of each content nothing can answer.
            source.refresh().await?;
            let (lists, rest): (Vec<Content>, Vec<Content>) = (source.pull.iter().copied())
                .partition(|c| lists_every.is_some() && *c == Content::Lists);
            let weak = || Arc::downgrade(&source);
            if let (Some(lists_every), false) = (lists_every, lists.is_empty()) {
                tokio::spawn(keep_current(weak(), lists, lists_every));
            }
            if !rest.is_empty() {
                tokio::spawn(keep_current(weak(), rest, every));
            }
            Ok(source)
        }
        (None, Some(dir)) => {
            let source = source(config, None, cx);
            for &content in &source.pull {
                let path = format!("{}/{}", dir.trim_end_matches('/'), content.file());
                source
                    .accept(content, cx.file(&path)?.as_bytes())
                    .map_err(|e| format!("{path}: {e}"))?;
            }
            Ok(Arc::new(source))
        }
        _ => Err("give either url (with clientId and clientSecret) or dir".into()),
    }
}

/// Lists assigned by the bundle's `ListUse` need `pull: [lists]` and the
/// frame prefix of a filtered snapshot.
fn assigned(config: &AppCenterConfig) -> Result<(), String> {
    if !config.pull.contains(&Content::Lists) {
        return Err("the ListUse assigns lists to this datasource, but pull has no lists".into());
    }
    let lists = config.contract.lists.as_ref();
    if lists
        .and_then(|l| l.filtered_generation_hash_prefix.as_ref())
        .is_none()
    {
        return Err("contract.lists.filteredGenerationHashPrefix is needed for the lists the ListUse assigns".into());
    }
    Ok(())
}

/// The configuration when it holds together: keys pinned, something to
/// pull, a contract for it, a list pace not too fast, key rules that only
/// widen the sensitive-key policy.
fn checked(mut config: AppCenterConfig) -> Result<AppCenterConfig, String> {
    config.list_keys =
        (std::mem::take(&mut config.list_keys).checked()).map_err(|e| format!("listKeys: {e}"))?;
    if config.signing_keys.is_empty() {
        return Err("signingKeys: pin at least one public key".into());
    }
    if config.pull.is_empty() {
        return Err("pull: name at least one of rules, tenants, lists, tenantConfig".into());
    }
    if config.pull.contains(&Content::Tree) && !config.pull.contains(&Content::Tenants) {
        return Err("pull: tree only adds to tenants".into());
    }
    config.contract.check(&config.pull)?;
    if (config.lists_refresh_seconds).is_some_and(|s| s < LISTS_REFRESH_MIN) {
        return Err(format!("listsRefreshSeconds: at least {LISTS_REFRESH_MIN}"));
    }
    Ok(config)
}

#[async_trait]
impl DatasourceType for AppCenter {
    fn kind(&self) -> &'static str {
        "appcenter"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<AppCenterConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config = checked(parse_config(config)?)?;
        if cx.assigned_lists().is_some() {
            assigned(&config)?;
        }
        let source = open(config, cx).await?;
        let native = source
            .pull
            .iter()
            .filter_map(|content| -> Option<Arc<dyn Any + Send + Sync>> {
                let source = Arc::clone(&source);
                match content {
                    Content::Rules => Some(Arc::new(source as Arc<dyn RuleSource>)),
                    Content::Tenants => Some(Arc::new(source as Arc<dyn TenantSource>)),
                    Content::Lists => Some(Arc::new(source as Arc<dyn ListSource>)),
                    Content::TenantConfig => Some(Arc::new(source as Arc<dyn TenantConfigSource>)),
                    // The tree only adds origins to what the tenants handle answers.
                    Content::Tree => None,
                }
            })
            .collect();
        Ok(Connection {
            native,
            generations: Some(Arc::clone(&source.generations)),
            ..Connection::default()
        })
    }
}
