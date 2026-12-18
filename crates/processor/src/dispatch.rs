//! Runs a plan for one event and decides what happens to the part after
//! the response: detached into the background pool, or awaited.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_engine::{Background, Event, ExecError, Plan, start};
use decyra_sdk::{Mode, RunResult, Runner, async_trait};
use tokio::sync::OwnedSemaphorePermit;
use tracing::warn;

use crate::metrics::Execution;
use crate::pool::{Place, Pool};
use crate::runtime::Runtime;

/// Where an answer's time went: until the response, and each node before it.
#[derive(Debug, Default)]
pub struct Timing {
    pub total: Duration,
    pub nodes: Vec<(String, Duration)>,
}

pub async fn execute(rt: &Arc<Runtime>, plan: Arc<Plan>, event: Event, mode: Mode) -> RunResult {
    execute_timed(rt, plan, event, mode).await.0
}

/// `execute`, with the time until the response and per node.
pub async fn execute_timed(
    rt: &Arc<Runtime>,
    plan: Arc<Plan>,
    event: Event,
    mode: Mode,
) -> (RunResult, Timing) {
    execute_in(rt, plan, event, mode, None).await
}

/// `execute_timed`; a detached background part takes a place in `pool`
/// (the entrypoint's own) instead of the global limit.
pub(crate) async fn execute_in(
    rt: &Arc<Runtime>,
    plan: Arc<Plan>,
    mut event: Event,
    mode: Mode,
    pool: Option<&Arc<Pool>>,
) -> (RunResult, Timing) {
    with_sources(rt, &mut event);
    let slot = match mode {
        Mode::Detach if plan.has_background() => {
            let Some(slot) = Slot::take(rt, pool) else {
                let busy = count(rt, &plan, RunResult::Busy, Duration::ZERO);
                return (busy, Timing::default());
            };
            Some(slot)
        }
        _ => None,
    };
    let began = Instant::now();
    let started = start(plan.clone(), event).await;
    let mut timing = Timing {
        total: began.elapsed(),
        nodes: Vec::new(),
    };
    let started = match started {
        Ok(started) => started,
        Err(error) => {
            let took = timing.total;
            return (count(rt, &plan, failed(&plan, error), took), timing);
        }
    };
    timing.nodes = started.timings;
    crate::slow::note(rt, &plan.name, &timing);
    if let Some(background) = started.background
        && let Err(error) = continue_after_response(rt, &plan, background, mode, slot).await
    {
        let took = began.elapsed();
        return (count(rt, &plan, failed(&plan, error), took), timing);
    }
    let took = timing.total;
    let done = count(rt, &plan, RunResult::Completed(started.response), took);
    (done, timing)
}

/// `meta.release` and `meta.sources`, unless the event brings them.
pub(crate) fn with_sources(rt: &Runtime, event: &mut Event) {
    let sources = &rt.metrics.sources;
    (event.meta.entry("release")).or_insert_with(|| sources.release_meta());
    (event.meta.entry("sources")).or_insert_with(|| sources.sources_meta());
}

/// What lets a detached background part run: a permit of the global
/// limit, or a place in the entrypoint's own pool.
enum Slot {
    Global(OwnedSemaphorePermit),
    Pool(Place),
}

impl Slot {
    fn take(rt: &Runtime, pool: Option<&Arc<Pool>>) -> Option<Self> {
        match pool {
            Some(pool) => pool.reserve().map(Self::Pool),
            None => (rt.background.clone().try_acquire_owned().ok()).map(Self::Global),
        }
    }
}

/// Awaits the background part (queues) or hands it to the pool (HTTP).
async fn continue_after_response(
    rt: &Runtime,
    plan: &Plan,
    background: Background,
    mode: Mode,
    slot: Option<Slot>,
) -> Result<(), ExecError> {
    match (mode, slot) {
        // A detached part always took a slot first.
        (Mode::Await, _) | (Mode::Detach, None) => background.run().await,
        (Mode::Detach, Some(Slot::Pool(place))) => {
            place.spawn(&rt.tasks, plan.name.clone(), background);
            Ok(())
        }
        (Mode::Detach, Some(Slot::Global(permit))) => {
            let name = plan.name.clone();
            rt.tasks.spawn(async move {
                let _permit = permit;
                if let Err(error) = background.run().await {
                    warn!(pipeline = %name, %error, "background part failed");
                }
            });
            Ok(())
        }
    }
}

/// Logs the detail; callers only learn which node failed.
pub(crate) fn failed(plan: &Plan, error: ExecError) -> RunResult {
    match error {
        ExecError::Timeout => RunResult::Timeout,
        ExecError::Node { node, message } => {
            warn!(pipeline = %plan.name, %node, %message, "execution failed");
            RunResult::Failed { node }
        }
    }
}

/// Counts the outcome and observes `took` (until the response, or until
/// the failure) under the same labels, so slow failures show too.
pub(crate) fn count(rt: &Runtime, plan: &Plan, result: RunResult, took: Duration) -> RunResult {
    let outcome = match &result {
        RunResult::Completed(_) => "ok",
        RunResult::Busy => "busy",
        RunResult::Timeout => "timeout",
        RunResult::Failed { .. } => "failed",
    };
    let execution = Execution {
        pipeline: plan.name.clone(),
        outcome,
    };
    rt.metrics.executions.get_or_create(&execution).inc();
    (rt.metrics.latency.get_or_create(&execution)).observe(took.as_secs_f64());
    result
}

/// Binds a trigger to its pipeline (per tenant); sets `meta.entrypoint`.
pub struct PipelineRunner {
    pub rt: Arc<Runtime>,
    pub entrypoint: String,
    pub target: Arc<crate::target::Target>,
}

#[async_trait]
impl Runner for PipelineRunner {
    async fn run(&self, mut event: Event, mode: Mode) -> RunResult {
        event
            .meta
            .insert("entrypoint".into(), self.entrypoint.clone().into());
        let _in_flight = self.rt.metrics.traffic.enter(&self.entrypoint);
        let selected =
            (self.target.rename(&mut event.payload)).and_then(|()| self.target.select(&mut event));
        match selected {
            Ok(plan) => execute(&self.rt, plan, event, mode).await,
            Err(reason) => {
                warn!(entrypoint = %self.entrypoint, %reason, "event refused");
                RunResult::Failed {
                    node: "tenant".into(),
                }
            }
        }
    }
}
