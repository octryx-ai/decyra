//! Drafts the workbench has loaded, by content digest. The studio sends the
//! whole draft with every call; calls on an unchanged draft reuse what an
//! earlier call wrote, built, loaded and compiled instead of doing it again.
//! Bounded by count, the least recently used goes first; a changed draft
//! (or a changed plugin set) has another digest and is loaded anew.
//! A draft in the project form (`server.yaml`, streams, library) is
//! compiled to its bundle once; every call runs on that bundle and its
//! problems point back into the project files.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use decyra_model::Bundle;
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use super::draft::{Draft, Written};
use crate::revision::Revision;
use crate::runtime::Runtime;
use crate::simulate::Simulator;

/// Loaded drafts kept by default (`DECYRA_WORKBENCH_DRAFTS`).
pub const DEFAULT_DRAFTS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
struct Use {
    result: &'static str,
}

/// `decyra_workbench_drafts_total{result="hit|miss"}`.
#[derive(Default)]
pub struct DraftMetrics {
    uses: Family<Use, Counter>,
}

impl DraftMetrics {
    pub fn register(&self, registry: &mut prometheus_client::registry::Registry) {
        registry.register(
            "workbench_drafts",
            "Workbench calls by whether the draft was already loaded (hit, miss)",
            self.uses.clone(),
        );
    }

    fn count(&self, hit: bool) {
        let result = if hit { "hit" } else { "miss" };
        self.uses.get_or_create(&Use { result }).inc();
    }
}

pub(super) struct Drafts {
    capacity: usize,
    /// Most recently used first.
    entries: Mutex<VecDeque<Arc<Loaded>>>,
}

/// One draft on disk, and what calls made of it so far.
pub(super) struct Loaded {
    key: String,
    written: Written,
    /// The bundle of a draft in the project form; `None` for a bundle.
    compiled: Option<crate::authoring::Compiled>,
    /// Built by `/check` or `/catalog`; only a clean draft has one.
    revision: OnceCell<Arc<Revision>>,
    /// As loaded for `/catalog` and `/profile-changes`.
    bundle: OnceCell<Arc<Bundle>>,
    /// Compiled for simulations; one runs at a time.
    simulator: tokio::sync::Mutex<Option<Simulator>>,
}

impl Drafts {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(VecDeque::new()),
        }
    }

    /// The loaded draft for `draft`: kept from an earlier call, or written now.
    pub fn get(&self, rt: &Runtime, draft: &Draft) -> Result<Arc<Loaded>> {
        let key = draft.digest(&format!(
            "{}{}",
            rt.registry.fingerprint(),
            draft.selection()
        ));
        if let Some(found) = self.take(&key) {
            rt.metrics.workbench.count(true);
            return Ok(found);
        }
        rt.metrics.workbench.count(false);
        let written = draft.write(&std::env::temp_dir())?;
        let root = draft.root(written.path())?;
        let compiled = crate::authoring::compile_role(&root, draft.role.as_deref())?;
        if compiled.is_none() && (draft.server.is_some() || draft.role.is_some()) {
            let message = "server and role apply only to a draft in the project form (server.yaml)";
            let error = super::coded::Coded::new("workbench.draft.notProject", json!({}), message);
            return Err(error.into());
        }
        let loaded = Arc::new(Loaded {
            key,
            written,
            compiled,
            revision: OnceCell::new(),
            bundle: OnceCell::new(),
            simulator: tokio::sync::Mutex::new(None),
        });
        if self.capacity == 0 {
            return Ok(loaded);
        }
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        // Another call may have written the same draft meanwhile.
        if let Some(first) = entries.iter().find(|e| e.key == loaded.key) {
            return Ok(Arc::clone(first));
        }
        entries.push_front(Arc::clone(&loaded));
        entries.truncate(self.capacity);
        Ok(loaded)
    }

    /// The entry with `key`, moved to the front.
    fn take(&self, key: &str) -> Option<Arc<Loaded>> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let at = entries.iter().position(|e| e.key == key)?;
        let found = entries.remove(at)?;
        entries.push_front(Arc::clone(&found));
        Some(found)
    }
}

impl Loaded {
    /// The bundle: the draft itself, or what its project form compiles to.
    pub fn dir(&self) -> &Path {
        self.compiled
            .as_ref()
            .map_or_else(|| self.written.path(), crate::authoring::Compiled::dir)
    }

    /// The warnings of a draft in the project form; none for a bundle.
    pub fn warnings(&self) -> &[serde_json::Value] {
        (self.compiled.as_ref()).map_or(&[], crate::authoring::Compiled::warnings)
    }

    /// Each failing case names where it is written (project form only).
    pub fn place_cases(&self, report: &mut crate::test_report::TestReport) {
        if let Some(compiled) = &self.compiled {
            compiled.place_cases(report);
        }
    }

    /// Whether the draft is in the project form (its bundle compiled).
    pub fn project_form(&self) -> bool {
        self.compiled.is_some()
    }

    /// `error` with its problems placed in the project files when the
    /// draft is in the project form; otherwise (and a coded refusal of the
    /// request) as it is.
    pub fn located(&self, error: anyhow::Error) -> anyhow::Error {
        match &self.compiled {
            Some(compiled) if !error.is::<super::coded::Coded>() => {
                let problems = compiled.remap(super::problems(&error));
                anyhow::Error::new(super::Problems(problems))
            }
            _ => error,
        }
    }

    /// Every problem of the draft; a clean draft keeps its revision, so
    /// the next check (and the catalog) need not build it again.
    pub async fn check(&self, rt: &Runtime) -> Result<Vec<Value>> {
        if self.revision.initialized() {
            return Ok(Vec::new());
        }
        let (problems, revision) = rt.check_built(self.dir()).await?;
        if let Some(revision) = revision {
            let _ = self.revision.set(Arc::new(revision));
        }
        Ok(problems)
    }

    pub async fn revision(&self, rt: &Runtime) -> Result<Arc<Revision>> {
        let build = || async {
            let secrets = rt.secrets();
            let built = Revision::build(self.dir(), &rt.registry, &secrets, &rt.metrics).await;
            Ok::<_, anyhow::Error>(Arc::new(built?))
        };
        self.revision.get_or_try_init(build).await.cloned()
    }

    pub async fn bundle(&self, rt: &Runtime) -> Result<Arc<Bundle>> {
        let load = || async {
            let bundle = decyra_model::load_dir_with(self.dir(), rt.artifacts.as_ref())?;
            Ok::<_, anyhow::Error>(Arc::new(bundle))
        };
        self.bundle.get_or_try_init(load).await.cloned()
    }

    /// Simulates `inputs` in order on `pipeline`, compiling the draft for
    /// it on first use.
    pub async fn simulate(
        &self,
        rt: &Runtime,
        pipeline: &str,
        inputs: &[Value],
    ) -> Result<Vec<Value>> {
        let mut guard = self.simulator.lock().await;
        let simulator = match &mut *guard {
            Some(simulator) => simulator,
            slot @ None => {
                let secrets = rt.secrets();
                let bundle = secrets.load(self.dir())?;
                slot.insert(Simulator::new(bundle, &rt.registry, &secrets).await?)
            }
        };
        simulator.run(&rt.registry, pipeline, inputs).await
    }

    /// One event simulated on `pipeline`.
    pub async fn simulate_one(&self, rt: &Runtime, pipeline: &str, input: &Value) -> Result<Value> {
        let mut steps = self
            .simulate(rt, pipeline, std::slice::from_ref(input))
            .await?;
        Ok(steps.pop().unwrap_or_default())
    }
}
