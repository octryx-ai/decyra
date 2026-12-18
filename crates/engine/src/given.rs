//! A test case's given values (`decyra test`): a given node does not run;
//! it finishes with its value in its place, after its own dependencies.

use std::time::Duration;

use decyra_sdk::Table;
use serde_json::{Map, Value};

use crate::output::Output;
use crate::plan::Plan;
use crate::run::Execution;

impl Execution {
    /// The given nodes do not run: each finishes with its value in its
    /// place, once its own dependencies have, so what depends on it still
    /// waits for those (a step reading `nodes.x` of an earlier step).
    pub(crate) fn give(&mut self, given: &Map<String, Value>) {
        if given.is_empty() {
            return;
        }
        let plan = self.plan.clone();
        for (i, node) in plan.nodes.iter().enumerate() {
            self.given[i] = given.get(&node.id).cloned();
        }
    }

    /// Finishes ready node `i` with its given value in its place (it does
    /// not run) and frees what waits for it; false for a node not given.
    pub(crate) fn hold_given(
        &mut self,
        i: usize,
        (waiting, ready): (&mut [usize], &mut Vec<usize>),
        sync: bool,
    ) -> bool {
        let Some(value) = self.given[i].take() else {
            return false;
        };
        self.finished(i, given_output(&value), Duration::ZERO);
        let plan = self.plan.clone();
        free_dependents(&plan, i, (waiting, ready), sync);
        true
    }
}

/// A given value as a node's output; a given null is a node without a
/// value, as a skipped one (onError: skip, a false `when`).
fn given_output(value: &Value) -> Output {
    if value.is_null() {
        Output::json(Value::Null)
    } else {
        Output::shared(Table::of(value))
    }
}

/// Counts node `done` off its dependents; those it was the last wait of
/// (and that run in this phase) are ready.
pub(crate) fn free_dependents(
    plan: &Plan,
    done: usize,
    (waiting, ready): (&mut [usize], &mut Vec<usize>),
    sync: bool,
) {
    for &next in &plan.nodes[done].dependents {
        waiting[next] -= 1;
        if waiting[next] == 0 && plan.sync[next] == sync {
            ready.push(next);
        }
    }
}
