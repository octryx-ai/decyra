//! Simulation: runs one pipeline of a bundle for a sample event without
//! effects outside the pod. Reads go to the real datasources, writes into an
//! overlay, publishes are recorded; triggers never start. Node types that may
//! act on the outside in other ways are refused (`NodeType::simulatable`).

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use decyra_engine::Program;
use decyra_sdk::{Connections, Registry};

use shadow::{Journal, wrap};

mod authored;
mod recorder;
mod run;
mod shadow;
pub(crate) use authored::place;
use run::run;
use serde_json::{Map, Value};

/// `inputs`: `[{payload, meta}]`, each part optional; `meta.simulation` is
/// set to `true`. The events run in order in one simulation: a later one
/// reads what an earlier one wrote. One result per event; `trace` adds
/// each run's steps (`crate::step_trace`).
pub async fn simulate(
    dir: &Path,
    (registry, secrets): (&Registry, &crate::secrets::Secrets),
    pipeline: &str,
    inputs: &[Value],
    trace: bool,
) -> Result<Vec<Value>> {
    let bundle = secrets.load(dir)?;
    simulate_with(&bundle, (registry, secrets), pipeline, inputs, trace).await
}

/// As `simulate`, for a loaded (possibly changed) bundle.
pub async fn simulate_bundle(
    bundle: &decyra_model::Bundle,
    registry: &Registry,
    secrets: &crate::secrets::Secrets,
    pipeline: &str,
    inputs: &[Value],
) -> Result<Vec<Value>> {
    simulate_with(bundle, (registry, secrets), pipeline, inputs, false).await
}

async fn simulate_with(
    bundle: &decyra_model::Bundle,
    (registry, secrets): (&Registry, &crate::secrets::Secrets),
    pipeline: &str,
    inputs: &[Value],
    trace: bool,
) -> Result<Vec<Value>> {
    refuse(bundle, registry, pipeline, &Map::new())?;
    let journal = Arc::new(Journal::default());
    let (program, _) = compile(bundle, registry, secrets, &journal).await?;
    let compiled = (&program, &*journal);
    let target = (pipeline, &Map::new());
    run(bundle, compiled, registry, target, inputs, trace).await
}

/// Whether `input` has the shape of one simulated event, `{payload,
/// meta?}` (or nothing: no payload): a bare payload sent by mistake is
/// named instead of failing later in a step.
pub(crate) fn check_input(input: &Value) -> Result<(), String> {
    const SHAPE: &str = "the simulate body needs {payload, meta?}";
    let got = match input {
        Value::Null => return Ok(()),
        Value::Object(map) if map.contains_key("payload") => return Ok(()),
        Value::Object(map) => {
            let other: Vec<&str> = (map.keys().map(String::as_str))
                .filter(|k| *k != "meta")
                .collect();
            if other.is_empty() {
                return Ok(());
            }
            format!("a map without payload (keys: {})", other.join(", "))
        }
        Value::Array(_) => "a list".to_owned(),
        Value::String(_) => "a text".to_owned(),
        Value::Number(_) => "a number".to_owned(),
        Value::Bool(_) => "a bool".to_owned(),
    };
    Err(format!("{SHAPE}; got {got}"))
}

/// A bundle compiled once for any number of simulations (the workbench
/// keeps one per unchanged draft). Each `run` starts from a clean journal
/// and overlay; the caller runs one at a time.
pub struct Simulator {
    bundle: decyra_model::Bundle,
    program: Program,
    journal: Arc<Journal>,
    /// The connections behind the stand-ins (an entrypoint's trigger).
    real: Connections,
}

impl Simulator {
    pub async fn new(
        bundle: decyra_model::Bundle,
        registry: &Registry,
        secrets: &crate::secrets::Secrets,
    ) -> Result<Self> {
        let journal = Arc::new(Journal::default());
        let (program, real) = compile(&bundle, registry, secrets, &journal).await?;
        Ok(Self {
            bundle,
            program,
            journal,
            real,
        })
    }

    /// Compiled on connections the caller opened (and may have changed,
    /// e.g. a list source serving a changed generation).
    pub fn on(
        bundle: decyra_model::Bundle,
        registry: &Registry,
        real: &Connections,
    ) -> Result<Self> {
        let journal = Arc::new(Journal::default());
        let program = shadowed(&bundle, registry, real, &journal)?;
        Ok(Self {
            bundle,
            program,
            journal,
            real: real.clone(),
        })
    }

    /// As `simulate`, on the compiled bundle.
    pub async fn run(
        &self,
        registry: &Registry,
        pipeline: &str,
        inputs: &[Value],
    ) -> Result<Vec<Value>> {
        self.run_given(registry, pipeline, inputs, &Map::new())
            .await
    }

    /// As `run`; the steps `given` names do not run, they yield the given
    /// value (a test case's `given`, `crate::testing`).
    pub(crate) async fn run_given(
        &self,
        registry: &Registry,
        pipeline: &str,
        inputs: &[Value],
        given: &Map<String, Value>,
    ) -> Result<Vec<Value>> {
        refuse(&self.bundle, registry, pipeline, given)?;
        self.journal.reset();
        let compiled = (&self.program, &*self.journal);
        run(
            &self.bundle,
            compiled,
            registry,
            (pipeline, given),
            inputs,
            false,
        )
        .await
    }

    /// A test run: reads see only what the run writes, except in `live`.
    pub(crate) fn isolate(&self, live: &[String]) {
        self.journal.isolate(live);
    }

    pub(crate) fn bundle(&self) -> &decyra_model::Bundle {
        &self.bundle
    }

    /// The compiled bundle and its connections for one more run, which
    /// starts from a clean journal and overlay (an entrypoint case).
    pub(crate) fn fresh(&self) -> (&decyra_model::Bundle, &Program, &Connections) {
        self.journal.reset();
        (&self.bundle, &self.program, &self.real)
    }
}

/// Refuses a pipeline with nodes that could act outside the simulation;
/// a given node does not run.
pub(crate) fn refuse(
    bundle: &decyra_model::Bundle,
    registry: &Registry,
    pipeline: &str,
    given: &Map<String, Value>,
) -> Result<()> {
    let spec =
        (bundle.pipelines.get(pipeline)).ok_or_else(|| anyhow!("no pipeline '{pipeline}'"))?;
    let nodes = spec
        .spec
        .nodes
        .iter()
        .filter(|n| !given.contains_key(&n.id));
    crate::record::refuse_effects(&nodes.cloned().collect::<Vec<_>>(), bundle, registry)
}

/// The bundle compiled on its datasources, writes and publishes going into
/// `journal`; and the real connections (e.g. for preparing triggers).
async fn compile(
    bundle: &decyra_model::Bundle,
    registry: &Registry,
    secrets: &crate::secrets::Secrets,
    journal: &Arc<Journal>,
) -> Result<(Program, Connections)> {
    let real = crate::connect::open(bundle, registry, secrets).await?;
    Ok((shadowed(bundle, registry, &real, journal)?, real))
}

/// The bundle compiled on `real` behind the simulation's stand-ins.
fn shadowed(
    bundle: &decyra_model::Bundle,
    registry: &Registry,
    real: &Connections,
    journal: &Arc<Journal>,
) -> Result<Program> {
    let mut shadow = Connections::default();
    for name in bundle.datasources.keys() {
        let connection = real.get(name).cloned().unwrap_or_default();
        shadow.insert(name.clone(), wrap(name, &connection, journal));
    }
    Ok(Program::compile(bundle, &shadow, registry)?)
}

/// As the simulation compiles it, for an entrypoint case: what it writes
/// and publishes is dropped; reads see only that, except in `live`.
pub(crate) async fn compile_shadowed(
    bundle: &decyra_model::Bundle,
    registry: &Registry,
    secrets: &crate::secrets::Secrets,
    live: &[String],
) -> Result<(Program, Connections)> {
    let journal = Arc::new(Journal::default());
    journal.isolate(live);
    compile(bundle, registry, secrets, &journal).await
}
