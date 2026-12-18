//! One store for all state (`DECYRA_STATE_STORES`): an installation keeps
//! profiles, context, counters, leases and pending entries in one store
//! type. A bundle whose state datasources use more than one type is
//! reported at load: `error` (default: the bundle does not load), `warn` (a
//! log line, e.g. while a bundle moves to one store) or `off`. Not counted:
//! a datasource that only serves as another's `cache`, a `readOnly` one (an
//! input another system writes) and `memory` (process-local, never shared).

use std::collections::{BTreeMap, BTreeSet};

use decyra_model::Bundle;
use decyra_model::datasource::Access;
use decyra_sdk::Connections;

/// The type whose state stays in one process; it holds nothing shared.
const PROCESS_LOCAL: &str = "memory";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Warn,
    Error,
    Off,
}

/// The mode `value` names (`None`: unset).
pub fn parse(value: Option<&str>) -> Result<Mode, String> {
    match value {
        Some("warn") => Ok(Mode::Warn),
        None | Some("error") => Ok(Mode::Error),
        Some("off") => Ok(Mode::Off),
        Some(other) => Err(format!(
            "DECYRA_STATE_STORES: error, warn or off, not '{other}'"
        )),
    }
}

/// The problem when `state` (datasource name, type) holds more than one
/// type, naming each type with its datasources.
#[must_use]
pub fn mixed(state: &[(String, String)]) -> Option<String> {
    let mut by_type: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, kind) in state {
        by_type.entry(kind).or_default().push(name);
    }
    if by_type.len() < 2 {
        return None;
    }
    let listed: Vec<String> = (by_type.iter())
        .map(|(kind, names)| format!("{kind} ({})", names.join(", ")))
        .collect();
    Some(format!(
        "state is kept in more than one store type: {}; choose one store for all state \
         (not counted: cache targets, readOnly inputs, memory, which is process-local)",
        listed.join(", ")
    ))
}

/// The datasources of `bundle` that count as state (name, type), given
/// which of them `offers_state`: not a cache target, not `readOnly`, not
/// process-local.
#[must_use]
pub fn counted(bundle: &Bundle, offers_state: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let caches: BTreeSet<&str> = (bundle.datasources.values())
        .filter_map(|d| d.spec.cache.as_ref().map(|c| c.datasource_ref.as_str()))
        .collect();
    (bundle.datasources.iter())
        .filter(|(name, d)| {
            !caches.contains(name.as_str())
                && d.spec.access == Access::ReadWrite
                && d.spec.kind != PROCESS_LOCAL
                && offers_state(name)
        })
        .map(|(name, d)| (name.clone(), d.spec.kind.clone()))
        .collect()
}

/// Checks the bundle's state datasources as `DECYRA_STATE_STORES` says.
pub(crate) fn check(bundle: &Bundle, connections: &Connections) -> anyhow::Result<()> {
    let mode =
        parse(std::env::var("DECYRA_STATE_STORES").ok().as_deref()).map_err(anyhow::Error::msg)?;
    if mode == Mode::Off {
        return Ok(());
    }
    let state = counted(bundle, |name| {
        connections.get(name).is_some_and(|c| c.state.is_some())
    });
    match (mixed(&state), mode) {
        (Some(problem), Mode::Error) => Err(anyhow::Error::msg(problem)),
        (Some(problem), _) => {
            tracing::warn!(%problem, "state stores");
            Ok(())
        }
        (None, _) => Ok(()),
    }
}
