//! Shared ordering of formula assignments.
use crate::parser::Expr;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "legacy-rhai")]
mod infer;
#[cfg(feature = "legacy-rhai")]
mod legacy;
#[cfg(feature = "legacy-rhai")]
pub use legacy::*;

pub enum Entry {
    Assign { name: String, formula: String },
    StopIf(String),
}

/// One parsed entry; `None` is `stopIf`.
pub type Parsed = (Option<String>, Expr);

/// Map form: each entry after the entries it reads; ties by name. An
/// entry reading itself reads its value before the set (its default).
pub(crate) fn order(parsed: Vec<Parsed>) -> Result<Vec<Parsed>, String> {
    let names: BTreeSet<String> = parsed.iter().filter_map(|(n, _)| n.clone()).collect();
    let mut waiting: BTreeMap<String, (Expr, BTreeSet<String>)> = BTreeMap::new();
    for (name, expr) in parsed {
        let Some(name) = name else {
            return Err("formula set: stopIf needs the list form of `set`".into());
        };
        let mut reads: BTreeSet<String> = crate::names::free(&expr);
        reads.retain(|n| names.contains(n) && *n != name);
        waiting.insert(name, (expr, reads));
    }
    let mut out = Vec::new();
    while !waiting.is_empty() {
        let ready = waiting
            .iter()
            .find(|(_, (_, reads))| reads.is_empty())
            .map(|(n, _)| n.clone());
        let Some(name) = ready else {
            let cycle: Vec<&str> = waiting.keys().map(String::as_str).collect();
            return Err(format!("formula set: {} read each other", cycle.join(", ")));
        };
        let (expr, _) = waiting.remove(&name).unwrap_or_else(|| unreachable!());
        for (_, reads) in waiting.values_mut() {
            reads.remove(&name);
        }
        out.push((Some(name), expr));
    }
    Ok(out)
}
