//! Saved test cases (`kind: TestSuite`, conventionally `tests/*.yaml`), run
//! as simulations: nothing is written or sent, and a case reads only what
//! it writes, except from the datasources its suite names in `liveStores`
//! (a store's contents must not decide a test). A case's `given` values
//! replace the steps of those names (they do not run); `expect` compares
//! the response and step values as subsets. Together with the block tests
//! this is what `decyra test` and the workbench report. A case that names
//! an entrypoint runs as an HTTP request (`crate::entry_case`).

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use decyra_model::Bundle;
use decyra_model::testsuite::{Expect, TestCase, mismatch};
use decyra_sdk::Registry;
use serde_json::{Value, json};

use crate::secrets::Secrets;
use crate::simulate::Simulator;
use crate::test_select::Selection;

pub(crate) use crate::given::{check_given, is_given, with_given};

/// The outcome of one saved case.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseResult {
    pub suite: String,
    pub case: String,
    /// `None` when it passed, otherwise the first difference.
    pub failure: Option<String>,
    /// Every expected value it did not get: (path below `expect`, actual).
    pub updates: Vec<(Vec<String>, Value)>,
    /// How long the case ran, in milliseconds.
    pub duration_ms: f64,
    /// Calls of library functions that name saved cases as evidence
    /// (`tests:`), by function, while the case ran.
    pub calls: std::collections::BTreeMap<String, u64>,
}

pub async fn run_suites(
    dir: &Path,
    registry: &Registry,
    secrets: &Secrets,
) -> Result<Vec<CaseResult>> {
    let bundle = secrets.load(dir)?;
    Ok(run_cases(&bundle, registry, secrets, &Selection::all())
        .await
        .0)
}

/// The cases `select` takes, in suite order, and how often the bundle was
/// compiled for them: once for all of them (each case still starts from a
/// clean simulation), once per case only when that compile fails.
pub(crate) async fn run_cases(
    bundle: &Bundle,
    registry: &Registry,
    secrets: &Secrets,
    select: &Selection,
) -> (Vec<CaseResult>, usize) {
    let mut run = Run {
        bundle,
        registry,
        secrets,
        simulator: None,
        compiled: false,
        routes: crate::entry_case::Routes::default(),
        builds: 0,
    };
    let mut results = Vec::new();
    let counting = crate::formulas::count_calls(bundle);
    for (suite, resource) in &bundle.test_suites {
        let pipeline = resource.spec.pipeline.as_deref();
        let live = &resource.spec.live_stores;
        for case in (resource.spec.cases.iter()).filter(|c| select.case(suite, &c.name)) {
            run.compile().await;
            let started = Instant::now();
            let (failure, updates) = run.check((pipeline, live), case).await;
            results.push(CaseResult {
                suite: suite.clone(),
                case: case.name.clone(),
                failure,
                updates,
                duration_ms: started.elapsed().as_secs_f64() * 1000.0,
                calls: if counting {
                    crate::formulas::calls()
                } else {
                    std::collections::BTreeMap::default()
                },
            });
        }
    }
    (results, run.builds)
}

/// One run of cases on one bundle, compiled on the first case.
struct Run<'a> {
    bundle: &'a Bundle,
    registry: &'a Registry,
    secrets: &'a Secrets,
    /// `None` after `compiled`: the bundle does not compile; every case
    /// then compiles its own (changed) bundle as before and reports what
    /// that finds.
    simulator: Option<Simulator>,
    compiled: bool,
    routes: crate::entry_case::Routes,
    builds: usize,
}

impl Run<'_> {
    async fn compile(&mut self) {
        if !self.compiled {
            self.compiled = true;
            self.builds += 1;
            let bundle = self.bundle.clone();
            let compiled = Simulator::new(bundle, self.registry, self.secrets).await;
            self.simulator = compiled.ok();
        }
    }

    /// The first difference of one case (`None` when it passed), and every
    /// expected value it did not get.
    async fn check(
        &mut self,
        (pipeline, live): (Option<&str>, &[String]),
        case: &TestCase,
    ) -> (Option<String>, Vec<(Vec<String>, Value)>) {
        let (bundle, registry, secrets) = (self.bundle, self.registry, self.secrets);
        let simulator = self.simulator.as_ref();
        match simulator {
            Some(sim) => sim.isolate(live),
            None => self.builds += 1,
        }
        let ran = match (&case.entrypoint, pipeline, simulator) {
            (Some(entrypoint), _, Some(sim)) => {
                let on = (sim, &mut self.routes);
                crate::entry_case::run_on(on, registry, secrets, entrypoint, case)
                    .await
                    .map(|answer| json!({ "response": answer }))
            }
            (Some(entrypoint), _, None) => {
                crate::entry_case::run(bundle, (registry, secrets, live), entrypoint, case)
                    .await
                    .map(|answer| json!({ "response": answer }))
            }
            (None, Some(pipeline), Some(sim)) => run_on(sim, registry, pipeline, case).await,
            (None, Some(pipeline), None) => {
                run_case(bundle, (registry, secrets, live), pipeline, case).await
            }
            (None, None, _) => Err(anyhow::anyhow!(
                "neither the case's entrypoint nor the suite's pipeline"
            )),
        };
        match ran {
            Err(error) => (Some(format!("{error:#}")), Vec::new()),
            Ok(sim) => (
                differs(&case.expect, &sim),
                crate::test_update::leaves(&case.expect, &sim),
            ),
        }
    }
}

/// One case on the run's compiled bundle: the given steps hold their
/// values instead of running.
async fn run_on(
    simulator: &Simulator,
    registry: &Registry,
    pipeline: &str,
    case: &TestCase,
) -> Result<Value> {
    check_given(simulator.bundle(), pipeline, &case.given)?;
    let request = case.request();
    let input = json!({"payload": request.payload, "meta": request.meta});
    let inputs = std::slice::from_ref(&input);
    let given = &case.given;
    let mut steps = simulator
        .run_given(registry, pipeline, inputs, given)
        .await?;
    Ok(steps.swap_remove(0))
}

/// One case on a bundle of its own, its given steps changed into `data`
/// steps (when the run's bundle does not compile).
async fn run_case(
    bundle: &Bundle,
    (registry, secrets, live): (&Registry, &Secrets, &[String]),
    pipeline: &str,
    case: &TestCase,
) -> Result<Value> {
    let request = case.request();
    let input = json!({"payload": request.payload, "meta": request.meta});
    let inputs = std::slice::from_ref(&input);
    let changed = if case.given.is_empty() {
        bundle.clone()
    } else {
        with_given(bundle, pipeline, &case.given)?
    };
    let simulator = Simulator::new(changed, registry, secrets).await?;
    simulator.isolate(live);
    let mut steps = simulator.run(registry, pipeline, inputs).await?;
    Ok(steps.swap_remove(0))
}

/// The first expected value the simulation did not deliver.
fn differs(expect: &Expect, sim: &Value) -> Option<String> {
    let response = expect
        .response
        .as_ref()
        .and_then(|want| mismatch(want, &sim["response"], "response"));
    let values = expect
        .values
        .iter()
        .map(|(name, want)| (name, want, "values"));
    let nodes = expect
        .nodes
        .iter()
        .map(|(name, want)| (name, want, "nodes"));
    response.or_else(|| {
        values.chain(nodes).find_map(|(name, want, label)| {
            mismatch(
                want,
                &sim["nodes"][name.as_str()],
                &format!("{label}.{name}"),
            )
        })
    })
}
