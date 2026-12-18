//! Executes a plan: the synchronous part up to `respond`, then the rest
//! as a separately driven background continuation.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_sdk::Table;
use decyra_sdk::at_end::AtEnd;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use rhai::{Dynamic, Scope};
use serde_json::{Map, Value};
use tracing::{Instrument, Span, info_span};

use decyra_sdk::{Event, Response};

use crate::error::ExecError;
use crate::node::{self, Action};
use crate::output::Output;
use crate::plan::Plan;

/// Result of the synchronous part.
pub struct Started {
    /// Set when the pipeline has a `respond` node.
    pub response: Option<Response>,
    /// Nodes still to run after the response; `None` when nothing is left.
    pub background: Option<Background>,
    /// Wall time of each node that ran before the response, in plan order.
    pub timings: Vec<(String, Duration)>,
}

/// The part of an execution that runs after the response.
pub struct Background(Execution);

impl Background {
    pub async fn run(mut self) -> Result<(), ExecError> {
        let deadline = Instant::now() + self.0.plan.background_timeout;
        // Child of the execution span: response and background form one trace.
        let span = info_span!(parent: &self.0.span, "background");
        self.0.run_phase(false, deadline).instrument(span).await?;
        self.0.commit();
        Ok(())
    }
}

/// Runs the synchronous part of `plan` for `event`.
pub async fn start(plan: Arc<Plan>, event: Event) -> Result<Started, ExecError> {
    start_given(plan, event, &Map::new()).await
}

/// As `start`; the nodes `given` names (a test case's given values) do
/// not run: each holds its value in its place, after its dependencies.
pub async fn start_given(
    plan: Arc<Plan>,
    event: Event,
    given: &Map<String, Value>,
) -> Result<Started, ExecError> {
    let execution = run_sync(plan, event, given).await?;
    let response = execution.response()?;
    let pending = execution.outputs.iter().any(Option::is_none);
    if !pending {
        execution.commit();
    }
    let timings = execution.ran();
    Ok(Started {
        response,
        background: pending.then_some(Background(execution)),
        timings,
    })
}

pub(crate) async fn run_sync(
    plan: Arc<Plan>,
    event: Event,
    given: &Map<String, Value>,
) -> Result<Execution, ExecError> {
    let deadline = Instant::now() + plan.timeout;
    let mut execution = Execution::new(plan, event);
    execution.give(given);
    let span = execution.span.clone();
    execution.run_phase(true, deadline).instrument(span).await?;
    Ok(execution)
}

/// The values of a record's fields (`decyra_sdk::Table::record`).
type Slots = Arc<Vec<Option<Dynamic>>>;

pub(crate) struct Execution {
    pub(crate) plan: Arc<Plan>,
    /// `event` and `meta` for scripts, converted once per execution.
    shared: (Dynamic, Dynamic),
    outputs: Vec<Option<Output>>,
    /// A test case's given values (`give`), by node: such a node does not
    /// run; it finishes with its value in its place, after its dependencies.
    pub(crate) given: Vec<Option<Value>>,
    /// Wall time of each node that ran.
    pub(crate) timings: Vec<Option<Duration>>,
    pub(crate) span: Span,
    /// The run's `replaceGauges` scope.
    written: Option<Arc<crate::replace::Written>>,
    /// What scripts see as `nodes` and `timings`: the finished nodes'
    /// outputs and wall times in the plan's record slots. Updated in place
    /// when a node finishes; a node that is still running keeps the values
    /// it started with (the update then copies the slots once).
    seen: (Slots, Slots, Slots),
    /// Each finished node in the order it finished, when asked for
    /// (`crate::trace`); `None` on the request path.
    pub(crate) trace: Option<Vec<crate::trace::Ran>>,
    /// Work for the end of the run (`decyra_sdk::at_end`): started when
    /// the execution is dropped, after success or failure.
    at_end: Arc<AtEnd>,
}

impl Drop for Execution {
    fn drop(&mut self) {
        self.at_end.run();
    }
}

impl Execution {
    pub(crate) fn new(plan: Arc<Plan>, event: Event) -> Self {
        let outputs = (0..plan.nodes.len()).map(|_| None).collect();
        let given = vec![None; plan.nodes.len()];
        let timings = vec![None; plan.nodes.len()];
        let Event { payload, mut meta } = event;
        // One clock reading per run: every step, the background part
        // included, sees the same time; a simulation or test may give it.
        meta.entry("now")
            .or_insert_with(|| Value::from(node::epoch_ms()));
        let shared = (Table::of(&payload), Table::of(&Value::Object(meta.clone())));
        let entrypoint = meta
            .get("entrypoint")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let span = info_span!("pipeline", pipeline = %plan.name, entrypoint);
        let written = (!plan.replace_gauges.is_empty())
            .then(|| crate::replace::Written::open(&plan.replace_gauges));
        let empty = Arc::new(vec![None; plan.fields.len()]);
        Self {
            plan,
            shared,
            outputs,
            given,
            timings,
            span,
            written,
            seen: (empty.clone(), empty.clone(), empty),
            trace: None,
            at_end: Arc::default(),
        }
    }

    /// Keeps node `i`'s result for the nodes that start after it.
    pub(crate) fn finished(&mut self, i: usize, output: Output, took: Duration) {
        let slot = self.plan.slots[i];
        let micros = rhai::INT::try_from(took.as_micros()).unwrap_or(rhai::INT::MAX);
        Arc::make_mut(&mut self.seen.0)[slot] = Some(output.to_rhai());
        Arc::make_mut(&mut self.seen.1)[slot] = Some(Dynamic::from_int(micros));
        self.outputs[i] = Some(output);
        self.timings[i] = Some(took);
    }

    /// Notes node `i` in the trace when one is kept; its output.
    fn note(
        &mut self,
        i: usize,
        result: Result<node::Done, ExecError>,
        took: Duration,
    ) -> Result<Output, ExecError> {
        if let Some(trace) = &mut self.trace {
            trace.push(crate::trace::Ran::of(i, &result, took));
        }
        if let Ok(node::Done {
            failure: Some(failure),
            ..
        }) = &result
        {
            let slot = self.plan.slots[i];
            Arc::make_mut(&mut self.seen.2)[slot] = Some(Table::of(failure));
        }
        result.map(|done| done.output)
    }

    /// Runs every node whose `sync` flag equals `sync`, in dependency order.
    pub(crate) async fn run_phase(
        &mut self,
        sync: bool,
        deadline: Instant,
    ) -> Result<(), ExecError> {
        let plan = self.plan.clone();
        let written = self.written.clone();
        let in_phase = |i: usize| plan.sync[i] == sync;
        let mut waiting: Vec<usize> = (0..plan.nodes.len())
            .map(|i| {
                plan.nodes[i]
                    .deps
                    .iter()
                    .filter(|&&d| self.outputs[d].is_none())
                    .count()
            })
            .collect();
        let mut ready: Vec<usize> = (0..plan.nodes.len())
            .filter(|&i| in_phase(i) && waiting[i] == 0 && self.outputs[i].is_none())
            .collect();
        let mut running = FuturesUnordered::new();
        let work = async {
            loop {
                // In order: what launches first runs before a failure ends the phase.
                let mut k = 0;
                while let Some(&i) = ready.get(k) {
                    k += 1;
                    if self.hold_given(i, (&mut waiting, &mut ready), sync) {
                        continue;
                    }
                    let at_end = Arc::clone(&self.at_end);
                    running.push(node::launch(&plan, i, (self.scope(), at_end), deadline));
                }
                ready.clear();
                let Some((done, result, took)) = running.next().await else {
                    return Ok(());
                };
                let output = self.note(done, result, took)?;
                self.finished(done, output, took);
                crate::given::free_dependents(&plan, done, (&mut waiting, &mut ready), sync);
            }
        };
        let work = tokio::time::timeout_at(deadline.into(), work);
        (crate::replace::within(written, work).await).map_err(|_| ExecError::Timeout)?
    }

    /// The run succeeded: its `replaceGauges` families keep what it wrote.
    pub(crate) fn commit(&self) {
        if let Some(written) = &self.written {
            written.commit(self.plan.observer.as_ref());
        }
    }

    /// Script context: `event`, `meta` and the finished `nodes`, all
    /// read-only tables (nothing is copied per node), and `timings`: the
    /// wall time of every finished node in microseconds. `nodes` and
    /// `timings` are records over the plan's node ids: a lookup is one hash.
    fn scope(&self) -> Scope<'static> {
        let fields = &self.plan.fields;
        let mut scope = Scope::new();
        scope.push_constant_dynamic("event", self.shared.0.clone());
        scope.push_constant_dynamic("meta", self.shared.1.clone());
        let nodes = Table::record(fields.clone(), self.seen.0.clone());
        scope.push_constant_dynamic("nodes", nodes);
        let timings = Table::record(fields.clone(), self.seen.1.clone());
        scope.push_constant_dynamic("timings", timings);
        let failures = Table::record(fields.clone(), self.seen.2.clone());
        scope.push_constant_dynamic("failures", failures);
        scope
    }

    /// Id and wall time of every node that ran so far, in plan order.
    fn ran(&self) -> Vec<(String, Duration)> {
        self.timings
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.map(|t| (self.plan.nodes[i].id.clone(), t)))
            .collect()
    }

    /// A node's output as JSON; `null` when it did not run.
    pub(crate) fn json(&self, i: usize) -> Result<Value, ExecError> {
        self.outputs[i]
            .as_ref()
            .map_or(Ok(Value::Null), Output::to_json)
            .map_err(|message| ExecError::Node {
                node: self.plan.nodes[i].id.clone(),
                message,
            })
    }

    pub(crate) fn response(&self) -> Result<Option<Response>, ExecError> {
        let Some(index) = self.plan.respond else {
            return Ok(None);
        };
        let Action::Respond { status, .. } = &self.plan.nodes[index].action else {
            return Ok(None);
        };
        if self.outputs[index].is_none() {
            return Ok(None);
        }
        Ok(Some(Response {
            status: *status,
            body: self.json(index)?,
        }))
    }
}
