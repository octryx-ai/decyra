//! Shared process state: the active revision, background capacity,
//! tracked tasks and the reload loop.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use arc_swap::ArcSwapOption;
use decyra_sdk::Registry;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{info, warn};

use crate::dispatch::PipelineRunner;
use crate::metrics::{Metrics, Reload};
use crate::revision::Revision;
use crate::settings::Settings;

mod plugins;
mod state;
mod stop;
mod watch;

pub struct Runtime {
    pub settings: Settings,
    pub metrics: Metrics,
    /// Permits for background continuations of HTTP executions.
    pub background: Arc<Semaphore>,
    /// Background continuations and queue consumers, drained on shutdown.
    pub tasks: TaskTracker,
    pub shutdown: CancellationToken,
    /// Set on the stop signal: not ready any more, but still serving.
    stopping: std::sync::atomic::AtomicBool,
    /// Every module linked into this binary.
    pub registry: Registry,
    /// Large bundle files behind pointers: store and local cache.
    pub artifacts: Arc<decyra_artifacts::Artifacts>,
    current: ArcSwapOption<Revision>,
    consumers: Mutex<CancellationToken>,
    /// The bundle state (`digest|plugins`) that failed to build last, and why.
    failed_digest: Mutex<Option<(String, String)>>,
    /// What the plugin providers could load when the active revision was
    /// built (a change, a new approved plugin version, rebuilds it), and
    /// the folder versions it uses.
    plugins: Mutex<plugins::Loaded>,
    /// Keeps the plugin folder equal to the approved plugins.
    plugin_sync: Option<crate::plugin_sync::PluginSync>,
}

impl Runtime {
    pub(crate) fn secrets(&self) -> crate::secrets::Secrets {
        crate::secrets::Secrets {
            dir: self.settings.secrets_dir.clone(),
            settings_dir: self.settings.settings_dir.clone(),
            artifacts: Some(self.artifacts.clone()),
        }
    }

    /// Config schemas of every type this processor can run, built-in nodes
    /// and the active bundle's plugin blocks included.
    pub fn schemas(&self) -> serde_json::Value {
        let registry = self
            .current()
            .map_or_else(|| self.registry.clone(), |r| r.registry.clone());
        let mut schemas = registry.schemas();
        if let Some(nodes) = schemas["nodes"].as_object_mut() {
            nodes.extend(decyra_engine::builtin_schemas());
        }
        schemas["contracts"] = serde_json::json!(decyra_engine::contracts(&registry));
        schemas
    }

    /// The JSON Schema of a bundle document (`decyra schemas bundle`), for
    /// `yaml-language-server` and forms: with the step forms of the plugin
    /// blocks the bundle in `dir` brings; without them if it does not load.
    pub fn bundle_schema(&self, dir: &Path) -> serde_json::Value {
        let bundle = self.secrets().load(dir).map_err(|e| e.to_string());
        let own = bundle.and_then(|b| Ok(self.registry.for_bundle(&b)?.into_owned()));
        let registry = own.inspect_err(|e| eprintln!("schema without the bundle's plugins: {e}"));
        decyra_engine::bundle_schema(registry.as_ref().unwrap_or(&self.registry))
    }

    pub fn new(settings: Settings) -> Arc<Self> {
        // Before any engine is built; later runtimes of the process keep it.
        decyra_sdk::set_script_limits(settings.script_limits);
        decyra_engine::set_node_cpu(settings.node_cpu);
        let shutdown = CancellationToken::new();
        let artifacts = Arc::new(decyra_artifacts::Artifacts::new(settings.artifacts.clone()));
        Arc::new(Self {
            background: Arc::new(Semaphore::new(settings.background_limit)),
            consumers: Mutex::new(shutdown.child_token()),
            metrics: Metrics::with_stats(
                settings.stats.clone().map(crate::stats::StatsSink::start),
            ),
            tasks: TaskTracker::new(),
            shutdown,
            stopping: std::sync::atomic::AtomicBool::new(false),
            registry: plugins::registry(&settings),
            plugin_sync: plugins::sync(&settings),
            settings,
            artifacts,
            current: ArcSwapOption::empty(),
            failed_digest: Mutex::new(None),
            plugins: Mutex::new(plugins::Loaded::default()),
        })
    }

    pub fn current(&self) -> Option<Arc<Revision>> {
        self.current.load_full()
    }

    pub fn is_ready(&self) -> bool {
        let stopping = self.stopping.load(std::sync::atomic::Ordering::Relaxed);
        self.current.load().is_some() && !stopping && !self.shutdown.is_cancelled()
    }

    /// Activates the configured bundle directory when its digest changed.
    pub async fn reload(self: &Arc<Self>) -> Result<bool> {
        let dir = self.settings.bundle.clone();
        self.load(&dir).await
    }

    /// Activates the bundle in `dir` when its digest differs from the active
    /// one. A failing bundle keeps the current revision and is not retried
    /// until its content changes; objects its pointers name that cannot be
    /// fetched yet, and datasources that cannot be connected yet, do not
    /// mark it as failing.
    pub async fn load(self: &Arc<Self>, dir: &Path) -> Result<bool> {
        let (digest, plugins) = self.digests(dir).await?;
        let state = format!("{digest}|{plugins}");
        let active = self.current().is_some_and(|r| r.digest == digest)
            && lock(&self.plugins).fingerprint == plugins;
        let known_bad = lock(&self.failed_digest)
            .as_ref()
            .is_some_and(|(bad, _)| *bad == state);
        if active || known_bad {
            return Ok(false);
        }
        // Fetching can fail for a while (store unreachable): not marked bad.
        let prepared = self.prepare(dir, false).await.inspect_err(|_| {
            self.count_reload("unresolved");
        })?;
        let built = Revision::build(dir, &self.registry, &self.secrets(), &self.metrics).await;
        drop(prepared);
        match built {
            Ok(revision) => {
                info!(digest = %revision.digest, "revision activated");
                self.count_reload("activated");
                self.remember_plugins(plugins, &revision);
                self.activate(&Arc::new(revision));
                Ok(true)
            }
            // Not connected (a datasource's service unreachable): tried again.
            Err(error) if error.is::<crate::connect::Unconnected>() => {
                self.count_reload("unresolved");
                Err(error)
            }
            Err(error) => {
                self.count_reload("rejected");
                *lock(&self.failed_digest) = Some((state, format!("{error:#}")));
                Err(error)
            }
        }
    }

    /// Why the bundle that failed to build last was rejected.
    pub fn rejection(&self) -> Option<String> {
        lock(&self.failed_digest)
            .as_ref()
            .map(|(_, why)| why.clone())
    }

    /// Loads, connects and compiles `dir` without activating it.
    /// Runs `pipeline` of the bundle in `dir` without outside effects (see `simulate`).
    pub async fn simulate(
        &self,
        dir: &Path,
        pipeline: &str,
        input: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.simulate_one(dir, pipeline, input, false).await
    }

    /// As `simulate`; `trace` adds the run's steps (`crate::step_trace`).
    pub(crate) async fn simulate_one(
        &self,
        dir: &Path,
        pipeline: &str,
        input: &serde_json::Value,
        trace: bool,
    ) -> Result<serde_json::Value> {
        let (inputs, secrets) = (std::slice::from_ref(input), self.secrets());
        let parts = (&self.registry, &secrets);
        let mut steps = crate::simulate::simulate(dir, parts, pipeline, inputs, trace).await?;
        Ok(steps.pop().unwrap_or_default())
    }

    /// Events in order in one simulation: each sees what earlier ones wrote.
    pub async fn simulate_steps(
        &self,
        dir: &Path,
        pipeline: &str,
        inputs: &[serde_json::Value],
    ) -> Result<Vec<serde_json::Value>> {
        let secrets = self.secrets();
        crate::simulate::simulate(dir, (&self.registry, &secrets), pipeline, inputs, false).await
    }

    /// The saved test cases of the bundle at `dir`, run as simulations.
    pub async fn test_suites(&self, dir: &Path) -> Result<Vec<crate::testing::CaseResult>> {
        crate::testing::run_suites(dir, &self.registry, &self.secrets()).await
    }

    /// Every problem of the bundle at `dir`: load diagnostics, and the
    /// problems of compiling what loaded; a clean bundle is also built
    /// like a revision (connections, entrypoints).
    pub async fn check(&self, dir: &Path) -> Result<Vec<serde_json::Value>> {
        Ok(self.check_built(dir).await?.0)
    }

    /// As `check`, with the revision a clean bundle was built into.
    pub async fn check_built(
        &self,
        dir: &Path,
    ) -> Result<(Vec<serde_json::Value>, Option<Revision>)> {
        let secrets = self.secrets();
        let (mut bundle, diagnostics) =
            decyra_model::load_dir_partly_with(dir, secrets.resolver())?;
        secrets.settle(&mut bundle)?;
        if diagnostics.is_empty() {
            let built = Revision::build(dir, &self.registry, &secrets, &self.metrics).await;
            return Ok(match built {
                Ok(revision) => (Vec::new(), Some(revision)),
                Err(error) => (crate::workbench::problems(&error), None),
            });
        }
        let load = anyhow::Error::new(decyra_model::LoadError { diagnostics });
        let mut problems = crate::workbench::problems(&load);
        let compiled = match crate::connect::open(&bundle, &self.registry, &self.secrets()).await {
            Ok(connections) => {
                decyra_engine::Program::compile(&bundle, &connections, &self.registry)
                    .map(|_| ())
                    .map_err(anyhow::Error::new)
            }
            Err(error) => Err(error),
        };
        if let Err(error) = compiled {
            problems.extend(crate::workbench::problems(&error));
        }
        Ok((problems, None))
    }

    /// Waits for in-flight work, at most the configured grace period.
    pub async fn drain(&self) {
        self.shutdown.cancel();
        self.tasks.close();
        let until = std::time::Instant::now() + self.settings.shutdown_grace;
        if tokio::time::timeout_at(until.into(), self.tasks.wait())
            .await
            .is_err()
        {
            warn!("shutdown grace period over; abandoning remaining tasks");
            self.metrics.traffic.pools.abandon();
        }
        // Buffered messages of the executions that ended, within the same grace.
        decyra_sdk::drain::drain_all(until).await;
    }

    fn activate(self: &Arc<Self>, revision: &Arc<Revision>) {
        self.metrics.families.publish(&revision.families);
        self.metrics.reset_business();
        (self.metrics.sources).publish(revision.generations.clone(), &revision.digest);
        self.current.store(Some(revision.clone()));
        let token = self.shutdown.child_token();
        let previous = std::mem::replace(&mut *lock(&self.consumers), token.clone());
        previous.cancel();
        for started in &revision.triggers {
            let runner = Arc::new(PipelineRunner {
                rt: self.clone(),
                entrypoint: started.entrypoint.clone(),
                target: started.target.clone(),
            });
            started.trigger.start(runner, &self.tasks, token.clone());
        }
    }

    fn count_reload(&self, result: &'static str) {
        self.metrics.reloads.get_or_create(&Reload { result }).inc();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
