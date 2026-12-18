//! `decyra lists diff`: what changes from one list folder to another, per
//! list and entry id: `new`, `changed`, `ended` (only `valid_to` moved
//! earlier or was set), `removed`, and `invalid` (rows of the new folder
//! that cannot be read or that `check` calls an error).

use std::collections::BTreeMap;

use crate::check::{Severity, check, shown};
use crate::index::ListEntry;
use crate::load::Loaded;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    New,
    Changed,
    Ended,
    Removed,
    Invalid,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Changed => "changed",
            Self::Ended => "ended",
            Self::Removed => "removed",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub list: String,
    pub kind: Kind,
    /// The entry id (masked if it looks like a card number), or for
    /// `invalid` the finding's code.
    pub entry: String,
    /// `file:line` in the new folder (in the old one for `removed`).
    pub at: String,
    pub detail: String,
}

type ById<'a> = BTreeMap<(&'a str, &'a str), (&'a str, &'a ListEntry)>;

fn by_id(loaded: &Loaded) -> ById<'_> {
    (loaded.lists.iter())
        .flat_map(|l| l.rows.iter())
        .map(|r| {
            (
                (r.entry.list.as_str(), r.entry.id.as_str()),
                (r.at.as_str(), &r.entry),
            )
        })
        .collect()
}

/// Every change from `old` to `new`, by list, kind and entry.
pub fn diff(old: &Loaded, new: &Loaded) -> Vec<Change> {
    let (before, after) = (by_id(old), by_id(new));
    let mut changes = Vec::new();
    for (&key, &(at, entry)) in &after {
        let found = match before.get(&key) {
            None => Some((Kind::New, shown(&entry.key))),
            Some((_, was)) if ended(was, entry) => {
                Some((Kind::Ended, format!("valid_to {}", time(entry.valid_to))))
            }
            Some((_, was)) if differs(was, entry) => {
                Some((Kind::Changed, fields(was, entry).join(", ")))
            }
            Some(_) => None,
        };
        changes.extend(found.map(|(kind, detail)| change(key, kind, at, detail)));
    }
    for (&key, &(at, entry)) in before.iter().filter(|(k, _)| !after.contains_key(*k)) {
        changes.push(change(key, Kind::Removed, at, shown(&entry.key)));
    }
    for finding in check(new)
        .into_iter()
        .filter(|f| f.severity == Severity::Error)
    {
        let key = (finding.list.as_str(), finding.code);
        changes.push(change(key, Kind::Invalid, &finding.at, finding.message));
    }
    changes.sort_by(|a, b| {
        (&a.list, a.kind, &a.entry, &a.at).cmp(&(&b.list, b.kind, &b.entry, &b.at))
    });
    changes
}

fn change((list, entry): (&str, &str), kind: Kind, at: &str, detail: String) -> Change {
    Change {
        list: list.to_owned(),
        kind,
        entry: shown(entry),
        at: at.to_owned(),
        detail,
    }
}

/// Equal entries, the list version aside (it follows the file).
fn differs(a: &ListEntry, b: &ListEntry) -> bool {
    !fields(a, b).is_empty()
}

/// Only `valid_to` changed, and the entry now ends earlier.
fn ended(was: &ListEntry, now: &ListEntry) -> bool {
    let earlier = now
        .valid_to
        .is_some_and(|to| was.valid_to.is_none_or(|before| to < before));
    let rest = ListEntry {
        valid_to: was.valid_to,
        ..now.clone()
    };
    earlier && fields(was, &rest).is_empty()
}

/// The names of the fields that differ.
fn fields(a: &ListEntry, b: &ListEntry) -> Vec<&'static str> {
    let pairs = [
        ("key_type", a.key_type != b.key_type),
        ("key", a.key != b.key),
        ("keys", a.also != b.also),
        ("tenant", a.tenant != b.tenant),
        ("risk_level", a.risk_level != b.risk_level),
        ("tags", a.tags != b.tags),
        ("valid_from", a.valid_from != b.valid_from),
        ("valid_to", a.valid_to != b.valid_to),
        ("source", a.source != b.source),
        ("reason", a.reason != b.reason),
    ];
    pairs
        .into_iter()
        .filter(|(_, d)| *d)
        .map(|(n, _)| n)
        .collect()
}

/// Epoch seconds as RFC 3339, `open` for none.
pub fn time(at: Option<i64>) -> String {
    at.and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(|| "open".to_owned(), |t| t.to_string())
}
