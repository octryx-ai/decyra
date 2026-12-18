//! A compiled node and how it executes.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use decyra_sdk::at_end::AtEnd;
use decyra_sdk::{Eval, Template};
use rhai::{AST, Dynamic, Scope};
use serde_json::Value;
use tracing::{Instrument, info_span};

use crate::error::ExecError;
use crate::output::Output;
use crate::plan::Plan;
use crate::trace::Outcome;

pub(crate) enum Action {
    Rhai(AST),
    /// A value built at compile time, shared read-only (`data` nodes).
    Data(Dynamic),
    Respond {
        status: u16,
        body: Template,
    },
    Module(Box<dyn decyra_sdk::Node>),
    Block(Box<crate::block_run::BlockUse>),
    Metric(Box<crate::metric::MetricNode>),
}

/// Time a fallback template may take once the node's deadline has passed.
const FALLBACK_BUDGET: Duration = Duration::from_millis(50);

/// What a failing node turns into (`onError`).
pub(crate) enum Recovery {
    Fail,
    /// The template's value becomes the node output.
    Fallback(Template),
    /// `null`, as if `when` were false.
    Skip,
}

pub(crate) struct CompiledNode {
    pub id: String,
    pub part: Option<String>,
    /// Where the node was written (`Node::authored_at`), for traces.
    pub authored_at: Option<String>,
    pub deps: Vec<usize>,
    pub dependents: Vec<usize>,
    pub when: Option<AST>,
    /// The node's own deadline, within the phase deadline.
    pub timeout: Option<Duration>,
    pub recovery: Recovery,
    pub action: Action,
}

/// A node's output and how it came about; `message` is the error a
/// recovery replaced, `failure` the same as `{message, status}` for
/// `failures.<node>`.
pub(crate) struct Done {
    pub output: Output,
    pub outcome: Outcome,
    pub message: Option<String>,
    pub failure: Option<Value>,
}

/// Why a node failed: the message and the status it reported, if any.
pub(crate) struct Failure {
    message: String,
    status: Option<u16>,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            status: None,
        }
    }
}

impl Done {
    fn of(output: Output, outcome: Outcome) -> Self {
        Self {
            output,
            outcome,
            message: None,
            failure: None,
        }
    }
}

/// Runs one node within its deadline; a failure turns into the recovery
/// value when one is set. The span records the error and the recovery.
pub(crate) async fn run(
    plan: &Plan,
    index: usize,
    (scope, at_end): (Scope<'static>, Arc<AtEnd>),
    deadline: Instant,
) -> Result<Done, ExecError> {
    let node = &plan.nodes[index];
    let deadline = node
        .timeout
        .map_or(deadline, |t| deadline.min(Instant::now() + t));
    let kept = (!matches!(node.recovery, Recovery::Fail)).then(|| scope.clone());
    let running = execute(plan, node, (scope, at_end), deadline);
    let result = tokio::time::timeout_at(deadline.into(), running)
        .await
        .unwrap_or_else(|_| Err(String::from("node deadline exceeded").into()));
    let failure = match result {
        Ok(done) => return Ok(done),
        Err(failure) => failure,
    };
    let span = tracing::Span::current();
    span.record("error", failure.message.as_str());
    span.record("otel.status_code", "ERROR");
    recover(plan, node, (kept, deadline), failure)
}

/// The recovery value of a failed node, or the failure.
fn recover(
    plan: &Plan,
    node: &CompiledNode,
    (kept, deadline): (Option<Scope<'static>>, Instant),
    Failure { message, status }: Failure,
) -> Result<Done, ExecError> {
    let span = tracing::Span::current();
    let (output, outcome) = match (&node.recovery, kept) {
        (Recovery::Skip, _) => {
            span.record("recovery", "skip");
            (Output::json(Value::Null), Outcome::Skipped)
        }
        (Recovery::Fallback(template), Some(scope)) => {
            span.record("recovery", "fallback");
            // After a timeout the node's deadline has passed: the fallback
            // gets a small budget of its own, or its template is cut off.
            let deadline = deadline.max(Instant::now() + FALLBACK_BUDGET);
            let mut ev = Eval::new(&plan.scripts, scope, deadline);
            let output = ev.template(template).map_err(|e| ExecError::Node {
                node: node.id.clone(),
                message: format!("{message}; fallback: {e}"),
            })?;
            (Output::json(output), Outcome::Fallback)
        }
        _ => {
            let node = node.id.clone();
            return Err(ExecError::Node { node, message });
        }
    };
    recovered(plan, node);
    Ok(Done {
        failure: Some(serde_json::json!({"message": message, "status": status})),
        message: Some(message),
        ..Done::of(output, outcome)
    })
}

fn recovered(plan: &Plan, node: &CompiledNode) {
    if let Some(observer) = &plan.observer {
        observer.node_recovered(&plan.name, &node.id);
    }
}
async fn execute(
    plan: &Plan,
    node: &CompiledNode,
    (scope, at_end): (Scope<'static>, Arc<AtEnd>),
    deadline: Instant,
) -> Result<Done, Failure> {
    let mut ev = Eval::new(&plan.scripts, scope, deadline).with_at_end(at_end);
    if let Some(when) = &node.when
        && !ev.condition(when)?
    {
        return Ok(Done::of(Output::json(Value::Null), Outcome::Skipped));
    }
    let output = match &node.action {
        Action::Rhai(ast) => ev.script_dynamic(ast).map(Output::rhai),
        Action::Data(value) => Ok(Output::shared(value.clone())),
        Action::Respond { body, .. } => ev.template(body).map(Output::json),
        Action::Module(module) => match module.run_value(&mut ev) {
            Some(value) => value.map(Output::rhai),
            None => module.run(&mut ev).await.map(Output::json),
        },
        Action::Block(used) => crate::block_run::run_use(used, plan, &mut ev)
            .await
            .map(Output::json),
        Action::Metric(metric) => crate::metric::run(metric, plan, &mut ev).map(Output::json),
    };
    output
        .map(|output| Done::of(output, Outcome::Ok))
        .map_err(|message| Failure {
            message,
            status: ev.failed_status(),
        })
}

/// One node as a future in its own span, a child of the phase span
/// (`pipeline` or `background`).
pub(crate) async fn launch(
    plan: &Plan,
    i: usize,
    (scope, at_end): (Scope<'static>, Arc<AtEnd>),
    deadline: Instant,
) -> (usize, Result<Done, ExecError>, Duration) {
    let node = &plan.nodes[i];
    let span = info_span!(
        "node",
        node = %node.id,
        part = node.part.as_deref(),
        authored_at = node.authored_at.as_deref(),
        error = tracing::field::Empty,
        recovery = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    let started = Instant::now();
    let running = run(plan, i, (scope, at_end), deadline).instrument(span);
    let (result, cpu) = if crate::cpu::on() {
        let (result, cpu) = crate::cpu::Timed::new(running).await;
        (result, Some(cpu))
    } else {
        (running.await, None)
    };
    let took = started.elapsed();
    if let Some(observer) = &plan.observer {
        observer.node_done(&plan.name, &plan.nodes[i].id, took, result.is_ok());
        if let Some(cpu) = cpu {
            observer.node_cpu(&plan.name, &plan.nodes[i].id, cpu);
        }
    }
    (i, result, took)
}

/// The wall clock in epoch milliseconds.
pub(crate) fn epoch_ms() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}
