//! Static types of untyped names of a set. A name whose first assignment
//! runs before anything reads it, and every value of which has one static
//! type, always holds that type where it is read: its reads compile like
//! those of a typed name (`IF(t, …)` on a boolean `t` is Rhai's `if`).

use std::collections::BTreeMap;

use super::Parsed;
use crate::registry::Ty;
use crate::typed::Types;

/// What the values assigned to each untyped name are: one type and
/// whether all are floats, or `None` once two differ.
pub(super) type Seen = BTreeMap<String, Option<(Ty, bool)>>;

/// Notes a value of `name`.
pub(super) fn note(seen: &mut Seen, name: &str, ty: Ty, float: bool) {
    let entry = seen.entry(name.to_owned()).or_insert(Some((ty, float)));
    *entry = match *entry {
        Some((t, f)) if t == ty && ty != Ty::Any => Some((t, f && float)),
        _ => None,
    };
}

/// The names with a static type: untyped, assigned before any entry reads
/// them (the entry that assigns first does not read them either), with
/// one known type in every value.
pub(super) fn types(parsed: &[Parsed], types: &Types, seen: &Seen) -> Vec<(String, Ty, bool)> {
    let mut first_assign = BTreeMap::new();
    let mut first_read: BTreeMap<String, usize> = BTreeMap::new();
    for (at, (name, e)) in parsed.iter().enumerate() {
        for read in crate::names::free(e) {
            first_read.entry(read).or_insert(at);
        }
        if let Some(name) = name {
            first_assign.entry(name.as_str()).or_insert(at);
        }
    }
    (seen.iter())
        .filter_map(|(name, kind)| Some((name, (*kind)?)))
        .filter(|(name, _)| !types.has(name))
        .filter(|(name, _)| {
            let assigned = first_assign.get(name.as_str());
            let read = first_read.get(name.as_str());
            assigned.is_some_and(|a| read.is_none_or(|r| r > a))
        })
        .map(|(name, (ty, float))| (name.clone(), ty, float))
        .collect()
}
