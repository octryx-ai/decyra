//! Whole executions at once (simulation, manual runs) and, when asked for,
//! their trace: every node that finished, in the order it finished, with
//! its outcome, its value and its wall time. The request path keeps no
//! trace.

use std::sync::Arc;
use std::time::{Duration, Instant};

use decyra_sdk::{Event, Response};
use serde_json::{Map, Value};
use tracing::Instrument;

use crate::error::ExecError;
use crate::node::{Action, Done};
use crate::plan::Plan;
use crate::run::Execution;

/// How a node finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// Its `when` was false, or `onError: skip` replaced a failure.
    Skipped,
    /// `onError: fallback` replaced a failure.
    Fallback,
    /// It failed; the execution stopped.
    Error,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Skipped => "skipped",
            Self::Fallback => "fallback",
            Self::Error => "error",
        }
    }
}

/// One finished node of a traced execution.
#[derive(Debug, Clone)]
pub struct Step {
    pub node: String,
    pub part: Option<String>,
    /// Where the node was written (`Node::authored_at`).
    pub authored_at: Option<String>,
    pub took: Duration,
    pub outcome: Outcome,
    /// The node's output; `null` for `data` nodes (their tables belong to
    /// the revision) and for a failed node.
    pub value: Value,
    /// The failure, also one a recovery replaced.
    pub message: Option<String>,
}

/// A node as the execution notes it; the value is read at the end.
pub(crate) struct Ran {
    index: usize,
    took: Duration,
    outcome: Outcome,
    message: Option<String>,
}

impl Ran {
    pub(crate) fn of(index: usize, result: &Result<Done, ExecError>, took: Duration) -> Self {
        let (outcome, message) = match result {
            Ok(done) => (done.outcome, done.message.clone()),
            Err(error) => (Outcome::Error, Some(error.to_string())),
        };
        Self {
            index,
            took,
            outcome,
            message,
        }
    }
}

/// A whole execution at once, for simulation.
pub struct Simulated {
    pub response: Option<Response>,
    /// Every node's output by id (nodes skipped by `when` are `null`). `data`
    /// nodes are left out: their tables belong to the revision, not the run.
    pub outputs: Map<String, Value>,
    /// Every node's wall time in microseconds, from start to result.
    pub timings: Map<String, Value>,
}

/// A traced execution: its result, and the steps up to the end or to the
/// failure.
pub struct Traced {
    pub result: Result<Simulated, ExecError>,
    pub steps: Vec<Step>,
}

/// Runs a whole execution at once, for simulation.
pub async fn run_all(plan: Arc<Plan>, event: Event) -> Result<Simulated, ExecError> {
    run_all_given(plan, event, &Map::new()).await
}

/// As `run_all` with `start_given`'s given values; given nodes are left
/// out of the outputs like `data` nodes.
pub async fn run_all_given(
    plan: Arc<Plan>,
    event: Event,
    given: &Map<String, Value>,
) -> Result<Simulated, ExecError> {
    let mut execution = Execution::new(plan, event);
    let response = finish(&mut execution, given).await?;
    simulated(&execution, response, given)
}

/// As `run_all_given`, with the trace of every node that finished, also
/// when the execution fails.
pub async fn run_traced(plan: Arc<Plan>, event: Event, given: &Map<String, Value>) -> Traced {
    let mut execution = Execution::new(plan, event);
    execution.trace = Some(Vec::new());
    let result = match finish(&mut execution, given).await {
        Ok(response) => simulated(&execution, response, given),
        Err(error) => Err(error),
    };
    Traced {
        result,
        steps: steps(&execution),
    }
}

/// Both phases one after the other; the response of the first.
async fn finish(
    execution: &mut Execution,
    given: &Map<String, Value>,
) -> Result<Option<Response>, ExecError> {
    let plan = execution.plan.clone();
    execution.give(given);
    let span = execution.span.clone();
    let deadline = Instant::now() + plan.timeout;
    execution.run_phase(true, deadline).instrument(span).await?;
    let response = execution.response()?;
    let deadline = Instant::now() + plan.background_timeout;
    execution.run_phase(false, deadline).await?;
    execution.commit();
    Ok(response)
}

fn simulated(
    execution: &Execution,
    response: Option<Response>,
    given: &Map<String, Value>,
) -> Result<Simulated, ExecError> {
    let (mut outputs, mut timings) = (Map::new(), Map::new());
    for (i, node) in execution.plan.nodes.iter().enumerate() {
        if !matches!(node.action, Action::Data(_)) && !given.contains_key(&node.id) {
            outputs.insert(node.id.clone(), execution.json(i)?);
        }
        let micros = execution.timings[i].map(|t| u64::try_from(t.as_micros()).unwrap_or(u64::MAX));
        timings.insert(node.id.clone(), micros.map_or(Value::Null, Value::from));
    }
    Ok(Simulated {
        response,
        outputs,
        timings,
    })
}

/// The noted nodes with their values; a value without a JSON form is
/// `null` with the reason as message.
fn steps(execution: &Execution) -> Vec<Step> {
    let ran = execution.trace.as_deref().unwrap_or_default();
    let step = |ran: &Ran| {
        let node = &execution.plan.nodes[ran.index];
        let table = matches!(node.action, Action::Data(_));
        let value = if table || ran.outcome == Outcome::Error {
            Ok(Value::Null)
        } else {
            execution.json(ran.index)
        };
        let (value, message) = match value {
            Ok(value) => (value, ran.message.clone()),
            Err(error) => (Value::Null, Some(error.to_string())),
        };
        Step {
            node: node.id.clone(),
            part: node.part.clone(),
            authored_at: node.authored_at.clone(),
            took: ran.took,
            outcome: ran.outcome,
            value,
            message,
        }
    };
    ran.iter().map(step).collect()
}
