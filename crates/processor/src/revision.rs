//! One active bundle revision: connections, compiled program, HTTP routes
//! and long-running triggers. Immutable once built; replaced as a whole.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use decyra_engine::{Plan, Program};
use decyra_model::Bundle;
use decyra_sdk::{Connections, Registry, Trigger, TriggerCx};

use crate::metrics::Metrics;
use crate::secrets::Secrets;
use crate::target::Target;
use jsonschema::Validator;

pub struct Revision {
    pub digest: String,
    /// Routes by upper-case method.
    routes: HashMap<String, matchit::Router<Route>>,
    /// Triggers that run on their own (queues, schedules), with their plan.
    pub triggers: Vec<Started>,
    program: Program,
    /// HTTP operations by path and method (`/_decyra/openapi`).
    api: serde_json::Map<String, serde_json::Value>,
    /// Variable catalog per pipeline (`/_decyra/catalog/{pipeline}`).
    catalogs: HashMap<String, serde_json::Value>,
    /// Dependency graph per pipeline (`/_decyra/graph/{pipeline}`), built when asked.
    pub graphs: crate::graph::Graphs,
    /// Resource, section and kind of each step (metric labels, slow log).
    pub node_labels: Arc<crate::node_labels::NodeLabels>,
    /// Declared metric families, shown once the revision is active.
    pub families: Arc<crate::families::Prepared>,
    /// SHA-256 of the objects its pointer files named (kept in the cache).
    pub artifacts: std::collections::BTreeSet<String>,
    /// The generations its datasources serve, by datasource.
    pub generations: Vec<(String, Arc<decyra_sdk::Generations>)>,
    /// The registry with the bundle's plugins (schemas, contracts).
    pub registry: Registry,
    /// The plugins it takes from the plugin folder: name and version (range).
    pub plugins: Vec<(String, String)>,
    /// How the request port serves new connections (`kind: Listener`).
    pub serving: Arc<crate::listener::Serving>,
}

/// A trigger that runs on its own, with its entrypoint and pipeline.
pub struct Started {
    pub entrypoint: String,
    pub trigger: Box<dyn Trigger>,
    pub target: Arc<Target>,
}

pub struct Route {
    pub entrypoint: String,
    pub target: Arc<Target>,
    pub schema: Option<Arc<Validator>>,
    pub authorizer: Option<Arc<dyn decyra_sdk::Authorizer>>,
}

impl Revision {
    /// Loads, connects, compiles and prepares `dir`; any problem leaves no revision.
    /// Nodes and cached reads are counted in `metrics`.
    pub async fn build(
        dir: &Path,
        registry: &Registry,
        secrets: &Secrets,
        metrics: &Metrics,
    ) -> Result<Self> {
        let bundle = secrets.load(dir)?;
        crate::read_only::check(&bundle)?;
        crate::formulas::libraries(&bundle)?;
        let connections = crate::connect::connect(&bundle, registry, secrets, &metrics.cache)
            .await
            .map_err(|e| anyhow!(crate::connect::Unconnected(e)))?;
        crate::state_stores::check(&bundle, &connections)?;
        let families = metrics.families.prepare(&bundle);
        let (node_labels, observer) = metrics.node_times(Arc::clone(&families), &bundle);
        let program = Program::compile_observed(&bundle, &connections, registry, Some(observer))?;
        let own = registry
            .for_bundle(&bundle)
            .map_err(|e| anyhow!(e))?
            .into_owned();
        let catalogs = crate::catalog::checked(&bundle, &program, &own, &connections)?;
        let mut revision = Self {
            digest: bundle.digest.clone(),
            routes: HashMap::new(),
            api: serde_json::Map::new(),
            triggers: Vec::new(),
            program,
            catalogs,
            graphs: crate::graph::Graphs::of(&bundle),
            node_labels,
            families,
            artifacts: (bundle.artifacts.values())
                .map(|p| p.sha256.clone())
                .collect(),
            generations: generations(&connections),
            registry: own,
            plugins: (bundle.plugins.iter())
                .filter(|(_, p)| p.spec.file.is_none())
                .map(|(name, p)| (name.clone(), p.spec.version.clone()))
                .collect(),
            serving: crate::listener::Serving::of(&bundle, secrets)?,
        };
        revision.prepare_triggers(&bundle, &connections, registry, secrets, metrics)?;
        Ok(revision)
    }

    /// The route and path parameters for a request, if any entrypoint matches.
    pub fn route(&self, method: &str, path: &str) -> Option<(&Route, Vec<(String, String)>)> {
        let found = self.routes.get(method)?.at(path).ok()?;
        let params = found
            .params
            .iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Some((found.value, params))
    }

    pub fn pipeline(&self, name: &str) -> Option<Arc<Plan>> {
        self.program.pipeline(name)
    }

    pub fn catalog(&self, pipeline: &str) -> Option<&serde_json::Value> {
        self.catalogs.get(pipeline)
    }

    /// Every pipeline's variable catalog.
    /// The `OpenAPI` document of the HTTP entrypoints.
    pub fn openapi(&self) -> serde_json::Value {
        crate::openapi::document(&self.api)
    }

    pub fn catalogs(&self) -> &HashMap<String, serde_json::Value> {
        &self.catalogs
    }

    fn prepare_triggers(
        &mut self,
        bundle: &Bundle,
        connections: &Connections,
        registry: &Registry,
        secrets: &Secrets,
        metrics: &Metrics,
    ) -> Result<()> {
        let files = |path: &str| bundle.file(path);
        let cx = TriggerCx::new(connections, &files);
        let pools = crate::pool::pools(bundle, &metrics.traffic.pools);
        for name in bundle.entrypoints.keys() {
            let context = || format!("entrypoint '{name}'");
            let trigger = prepare(bundle, name, registry, secrets, &cx).with_context(context)?;
            let seen = &metrics.fields;
            let mut target = crate::target::build(bundle, name, &self.program, registry, seen)
                .with_context(context)?;
            target.pool = pools.get(name).cloned();
            let target = Arc::new(target);
            match trigger.route() {
                Some(route) => self.add_route(name, route, target).with_context(context)?,
                None if target.pool.is_some() => {
                    return Err(anyhow!("background only on HTTP entrypoints"))
                        .with_context(context);
                }
                None => self.triggers.push(Started {
                    entrypoint: name.clone(),
                    trigger,
                    target,
                }),
            }
        }
        Ok(())
    }

    fn add_route(
        &mut self,
        entrypoint: &str,
        route: decyra_sdk::HttpRoute,
        target: Arc<Target>,
    ) -> Result<()> {
        let operation = crate::openapi::operation(entrypoint, &route, &target);
        let path = self
            .api
            .entry(route.path.clone())
            .or_insert_with(|| serde_json::json!({}));
        path[route.method.to_lowercase()] = operation;
        let schema = validator(route.input_schema)?;
        let target = Route {
            entrypoint: entrypoint.to_owned(),
            target,
            schema,
            authorizer: route.authorizer,
        };
        self.routes
            .entry(route.method)
            .or_default()
            .insert(&route.path, target)?;
        Ok(())
    }
}

/// The trigger of entrypoint `name`, prepared with its resolved config.
pub(crate) fn prepare(
    bundle: &Bundle,
    name: &str,
    registry: &Registry,
    secrets: &Secrets,
    cx: &TriggerCx<'_>,
) -> Result<Box<dyn Trigger>> {
    let spec = &bundle.entrypoints[name].spec;
    let kind = (registry.trigger_type(&spec.kind))
        .ok_or_else(|| anyhow!("no module provides entrypoint type '{}'", spec.kind))?;
    let config = secrets.resolve(&spec.config).map_err(|e| anyhow!(e))?;
    kind.prepare(&config, cx).map_err(|e| anyhow!(e))
}

/// The validator of a route's input schema, if it has one.
pub(crate) fn validator(schema: Option<serde_json::Value>) -> Result<Option<Arc<Validator>>> {
    schema
        .map(|schema| jsonschema::validator_for(&schema).map(Arc::new))
        .transpose()
        .map_err(|e| anyhow!("input schema: {e}"))
}

/// Datasources that serve generations, by name.
fn generations(connections: &Connections) -> Vec<(String, Arc<decyra_sdk::Generations>)> {
    let mut served: Vec<_> = (connections.iter())
        .filter_map(|(name, c)| Some((name.clone(), Arc::clone(c.generations.as_ref()?))))
        .collect();
    served.sort_by(|a, b| a.0.cmp(&b.0));
    served
}
