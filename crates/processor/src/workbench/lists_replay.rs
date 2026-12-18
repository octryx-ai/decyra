//! The replay behind `POST /lists-impact`: the draft's datasources opened
//! once, the list source of each changed list pinned to the generation it
//! serves now ("before") and to that generation with the change applied
//! ("after"); the same simulation as `/simulate` and `decyra lists impact`
//! runs every request on both.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use decyra_model::Bundle;
use decyra_module_lists::change::{Added, Change, Fixed};
use decyra_module_lists::{ListIndex, ListSource};
use decyra_sdk::{Connection, Connections};
use serde_json::{Value, json};

use super::coded::Coded;
use super::lists_impact::{AddedKey, ListChange, ListsImpactRequest};
use super::lists_tally::Tally;
use crate::lists::impact::{entered, target};
use crate::runtime::Runtime;
use crate::simulate::Simulator;

/// How long the requests may replay; the rest is left out.
const BUDGET: Duration = Duration::from_secs(8);

/// How the replayed pipeline checks one list.
#[derive(Default)]
pub(super) struct Checked {
    /// The steps that check it, each with the datasource it reads.
    pub steps: Vec<(String, String)>,
    /// The key types its checks name in `match`.
    key_types: BTreeSet<String>,
}

pub(super) async fn replay(
    rt: &Runtime,
    bundle: Bundle,
    request: &ListsImpactRequest,
    cut: bool,
) -> Result<Value> {
    let entrypoint = request.entrypoint.as_deref();
    let pipeline = target(&bundle, request.pipeline.as_deref(), entrypoint)?;
    let checked = checked(&bundle, &pipeline, &request.lists)?;
    let real = crate::connect::open(&bundle, &rt.registry, &rt.secrets()).await?;
    let pinned = pin(&real, &checked, &request.lists)?;
    let mut tally = Tally::new(&checked, &pinned.generations);
    if !pinned.generations.is_empty() {
        let before = Simulator::on(bundle.clone(), &rt.registry, &pinned.before)?;
        let after = Simulator::on(bundle, &rt.registry, &pinned.after)?;
        let deadline = tokio::time::Instant::now() + BUDGET;
        for input in &request.requests {
            let mut input = input.clone();
            entered(&mut input, entrypoint)?;
            let inputs = std::slice::from_ref(&input);
            let both = async {
                let old = before.run(&rt.registry, &pipeline, inputs).await?;
                let new = after.run(&rt.registry, &pipeline, inputs).await?;
                anyhow::Ok((old, new))
            };
            let Ok(both) = tokio::time::timeout_at(deadline, both).await else {
                tally.timed_out();
                break;
            };
            let (old, new) = both?;
            tally.add(&old[0], &new[0]);
        }
    }
    Ok(tally.answer(&pipeline, cut))
}

/// The lists of `changes` as the pipeline checks them; a list it does not
/// check is refused.
fn checked(
    bundle: &Bundle,
    pipeline: &str,
    changes: &BTreeMap<String, ListChange>,
) -> Result<BTreeMap<String, Checked>, Coded> {
    let mut found = checks_of(bundle, Some(pipeline));
    found.retain(|list, _| changes.contains_key(list));
    if let Some(list) = changes.keys().find(|l| !found.contains_key(*l)) {
        let params = json!({"list": list, "pipeline": pipeline});
        if checks_of(bundle, None).contains_key(list) {
            let message = format!("pipeline '{pipeline}' checks no list '{list}'");
            return Err(Coded::new("workbench.lists.notChecked", params, message));
        }
        let message = format!("no step of the draft checks a list '{list}'");
        return Err(Coded::new("workbench.lists.unknown", params, message));
    }
    Ok(found)
}

/// Every list the `list_match` steps of `pipeline` (or of every pipeline)
/// check.
fn checks_of(bundle: &Bundle, pipeline: Option<&str>) -> BTreeMap<String, Checked> {
    let mut found: BTreeMap<String, Checked> = BTreeMap::new();
    let pipelines = (bundle.pipelines.iter()).filter(|(n, _)| pipeline.is_none_or(|p| p == *n));
    let steps = pipelines.flat_map(|(_, p)| &p.spec.nodes);
    for step in steps.filter(|n| n.kind == "list_match") {
        let source = step.config.get("source").and_then(Value::as_str);
        let checks = step.config.get("checks").and_then(Value::as_object);
        for check in checks.into_iter().flat_map(|c| c.values()) {
            let Some(list) = check.get("list").and_then(Value::as_str) else {
                continue;
            };
            let entry = found.entry(list.to_owned()).or_default();
            let at = (step.id.clone(), source.unwrap_or_default().to_owned());
            if !entry.steps.contains(&at) {
                entry.steps.push(at);
            }
            let how = check.get("match").and_then(Value::as_object);
            entry
                .key_types
                .extend(how.into_iter().flat_map(|m| m.keys().cloned()));
        }
    }
    found
}

/// The connections before and after, and the generation each list's
/// change applies to (lists of a source without list data are missing).
pub(super) struct Pinned {
    before: Connections,
    after: Connections,
    pub generations: BTreeMap<String, String>,
}

fn pin(
    real: &Connections,
    checked: &BTreeMap<String, Checked>,
    lists: &BTreeMap<String, ListChange>,
) -> Result<Pinned, Coded> {
    let (mut before, mut after) = (real.clone(), real.clone());
    let mut generations = BTreeMap::new();
    let sources: BTreeSet<&str> = (checked.values())
        .flat_map(|c| c.steps.iter().map(|(_, d)| d.as_str()))
        .collect();
    for name in sources {
        let Some(connection) = real.get(name) else {
            continue;
        };
        let source = connection.native::<Arc<dyn ListSource>>();
        let Some(base) = source.and_then(|s| s.current().ok()) else {
            continue;
        };
        let mut changes = BTreeMap::new();
        for (list, c) in checked.iter().filter(|(_, c)| reads(c, name)) {
            changes.insert(list.clone(), change(list, &lists[list], &base, c)?);
            generations.insert(list.clone(), base.generation.clone());
        }
        let next = Arc::new(base.changed(&changes));
        before.insert(name.to_owned(), serving(connection, base));
        after.insert(name.to_owned(), serving(connection, next));
    }
    // A list read through a source without list data has no figures.
    generations.retain(|list, _| {
        let sources = checked[list].steps.iter().map(|(_, d)| d.as_str());
        sources.into_iter().all(|d| has_lists(real, d))
    });
    Ok(Pinned {
        before,
        after,
        generations,
    })
}

fn reads(checked: &Checked, datasource: &str) -> bool {
    checked.steps.iter().any(|(_, d)| d == datasource)
}

fn has_lists(real: &Connections, datasource: &str) -> bool {
    let source = real
        .get(datasource)
        .and_then(Connection::native::<Arc<dyn ListSource>>);
    source.is_some_and(|s| s.current().is_ok())
}

/// `connection` with its list source serving `index` only.
fn serving(connection: &Connection, index: Arc<ListIndex>) -> Connection {
    let mut connection = connection.clone();
    (connection.native).retain(|h| Arc::clone(h).downcast::<Arc<dyn ListSource>>().is_err());
    let source: Arc<dyn ListSource> = Arc::new(Fixed(index));
    connection.native.push(Arc::new(source));
    connection
}

/// The change of `list` with a key type for every added key: its own, the
/// list's only key type, or the only one its checks match.
fn change(
    list: &str,
    c: &ListChange,
    base: &ListIndex,
    checked: &Checked,
) -> Result<Change, Coded> {
    let only = || match base.key_types(list).as_slice() {
        [one] => Some((*one).to_owned()),
        _ => (checked.key_types.len() == 1).then(|| checked.key_types.iter().next().cloned())?,
    };
    let mut added = Vec::with_capacity(c.added.len());
    for key in &c.added {
        let (key, key_type) = match key {
            AddedKey::Typed { key, key_type } => (key.clone(), key_type.clone()),
            AddedKey::Key(key) => (key.clone(), only().ok_or_else(|| ambiguous(list))?),
        };
        added.push(Added { key, key_type });
    }
    Ok(Change {
        tenant: c.tenant.clone().filter(|t| !t.is_empty()),
        added,
        removed: c.removed.clone(),
    })
}

fn ambiguous(list: &str) -> Coded {
    let message = format!(
        "list '{list}': no single key type for the added keys; add them as {{key, keyType}}"
    );
    Coded::new("workbench.lists.keyType", json!({"list": list}), message)
}
