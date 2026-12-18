//! `ListUse`: the lists a server uses, each from a datasource that delivers
//! lists (`appcenter` or `lists`). The authoring system's list management
//! writes it into the bundle (`lists.yaml`); a datasource named here
//! delivers only the lists assigned to it, and a step may check only an
//! assigned list. Without a `ListUse` every list is delivered and usable.
//!
//! ```yaml
//! apiVersion: decyra.io/v1alpha1
//! kind: ListUse
//! metadata: {name: lists}
//! spec:
//!   lists:
//!     - {name: blocked_cards, source: authoring}
//!     - {name: allowed_merchants, source: files}
//! ```

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::bundle::Bundle;
use crate::diagnostic::{Code, Diagnostic};
use crate::pipeline::PipelineSpec;
use crate::{Origin, Resource};

/// Datasource types that deliver lists.
const LIST_SOURCES: [&str; 2] = ["appcenter", "lists"];

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListUseSpec {
    /// The assigned lists; each name once.
    pub lists: Vec<AssignedList>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignedList {
    /// The list's name as its source delivers it.
    pub name: String,
    /// The datasource that delivers it (type `appcenter` or `lists`).
    pub source: String,
}

impl Bundle {
    /// The lists the bundle's `ListUse` assigns to datasource `source`,
    /// unique and sorted by UTF-8 bytes; `None` when it assigns none.
    pub fn assigned_lists(&self, source: &str) -> Option<Vec<String>> {
        let names: BTreeSet<&str> = (self.list_uses.values())
            .flat_map(|u| &u.spec.lists)
            .filter(|l| l.source == source)
            .map(|l| l.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.into_iter().map(str::to_owned).collect())
    }
}

/// At most one `ListUse`; each name once and usable in `?lists=`; each
/// source a datasource that delivers lists. With one, every list a
/// `list_match` step checks must be assigned (`list-not-assigned`).
pub(crate) fn check(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    let mut uses = bundle.list_uses.values();
    let Some(first) = uses.next() else {
        return;
    };
    for other in uses {
        let message = format!("only one ListUse per bundle, found also {}", first.origin);
        diagnostics.push(located(
            bundle,
            Code::Duplicate,
            &other.origin,
            "metadata.name",
            message,
        ));
    }
    let mut seen = BTreeSet::new();
    for (i, list) in first.spec.lists.iter().enumerate() {
        let duplicate = !seen.insert(list.name.as_str());
        entry(bundle, &first.origin, i, list, duplicate, diagnostics);
    }
    let assigned: BTreeSet<&str> = first.spec.lists.iter().map(|l| l.name.as_str()).collect();
    for pipeline in bundle.pipelines.values() {
        unassigned(bundle, pipeline, &assigned, diagnostics);
    }
}

/// One assigned list: a usable name, once, from a datasource of lists.
fn entry(
    bundle: &Bundle,
    origin: &Origin,
    i: usize,
    list: &AssignedList,
    duplicate: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let refuse = |code, field: &str, message: String| {
        located(
            bundle,
            code,
            origin,
            &format!("spec.lists[{i}].{field}"),
            message,
        )
    };
    let name = &list.name;
    if duplicate {
        diagnostics.push(refuse(
            Code::Duplicate,
            "name",
            format!("list '{name}' is assigned twice"),
        ));
    }
    if name.is_empty() || name.trim() != name || name.contains([',', '\0']) {
        let message =
            format!("expected a list name without ',' or blanks around it, found '{name}'");
        diagnostics.push(refuse(Code::Name, "name", message));
    }
    let source = &list.source;
    let message = match bundle.datasources.get(source) {
        Some(d) if LIST_SOURCES.contains(&d.spec.kind.as_str()) => return,
        Some(d) => format!(
            "Datasource '{source}' has type '{}'; lists come from type appcenter or lists",
            d.spec.kind
        ),
        None => format!("Datasource '{source}' does not exist"),
    };
    diagnostics.push(refuse(Code::MissingRef, "source", message));
}

/// Every check of a `list_match` step (or node) whose list is not assigned.
fn unassigned(
    bundle: &Bundle,
    pipeline: &Resource<PipelineSpec>,
    assigned: &BTreeSet<&str>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for (step, at, checks) in list_calls(&pipeline.spec) {
        let checks = checks.and_then(Value::as_object).into_iter().flatten();
        for (check, body) in checks {
            let Some(list) = body.get("list").and_then(Value::as_str) else {
                continue;
            };
            if assigned.contains(list) {
                continue;
            }
            let message =
                format!("step '{step}' checks list '{list}', which the ListUse does not assign");
            let path = format!("{at}.checks.{check}.list");
            let origin = &pipeline.origin;
            let diagnostic = located(bundle, Code::ListNotAssigned, origin, &path, message);
            diagnostics.push(diagnostic.with_params(json!({"step": step, "list": list})));
        }
    }
}

/// Each `list_match` call: its value name, its path and its `checks`.
/// Steps are lowered to nodes, so the steps are read where there are any.
fn list_calls(spec: &PipelineSpec) -> Vec<(String, String, Option<&Value>)> {
    if spec.steps.is_empty() {
        let nodes = spec.nodes.iter().enumerate();
        return (nodes.filter(|(_, n)| n.kind == "list_match"))
            .map(|(i, n)| {
                (
                    n.id.clone(),
                    format!("spec.nodes[{i}]"),
                    n.config.get("checks"),
                )
            })
            .collect();
    }
    let steps = spec.steps.iter().enumerate();
    (steps.filter(|(_, s)| s.block_name() == "list_match"))
        .map(|(i, s)| {
            let at = format!("spec.steps[{i}].{}", s.block);
            (s.value_name().to_owned(), at, s.args.get("checks"))
        })
        .collect()
}

pub(crate) fn located(
    bundle: &Bundle,
    code: Code,
    origin: &Origin,
    path: &str,
    message: String,
) -> Diagnostic {
    let position =
        (bundle.sources.get(&origin.file)).and_then(|map| map.position(origin.document, path));
    Diagnostic::new(code, origin, message).located(&origin.file, position)
}
