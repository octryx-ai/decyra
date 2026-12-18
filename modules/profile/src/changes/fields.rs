//! The changes of one profile type, field by field: added, removed,
//! deprecated, dropped, renamed, or changed in its type or parameters.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::params::{Verdict, verdict};
use super::{Finding, Part, Severity};
use crate::fields::Field;
use crate::spec::{Life, Spec};

pub(super) fn compare(
    profile: &str,
    old: &[Spec],
    new: &[Spec],
    uses: &dyn Fn(&str) -> Vec<Value>,
) -> Vec<Finding> {
    let before: HashMap<&str, &Spec> = old.iter().map(|s| (s.name.as_str(), s)).collect();
    let mut changes = Vec::new();
    for spec in new {
        let change = match before.get(spec.name.as_str()) {
            Some(was) => kept(profile, was, spec, uses),
            None => match spec.renamed_from.as_deref() {
                Some(from) => Some(renamed(profile, before.get(from).copied(), spec, uses)),
                None => spec.is_active().then(|| added(profile, spec, uses)),
            },
        };
        changes.extend(change);
    }
    let taken_over = |name: &str| new.iter().any(|s| s.renamed_from.as_deref() == Some(name));
    for was in old {
        let gone = !new.iter().any(|s| s.name == was.name) && !taken_over(&was.name);
        if gone && was.life != Life::Drop {
            changes.push(removed(profile, was, uses));
        }
    }
    changes
}

fn added(profile: &str, spec: &Spec, uses: &dyn Fn(&str) -> Vec<Value>) -> Finding {
    let message = "New field: profiles stored before read it as absent (null); from their \
                   next event on it is partial, counting since that event.";
    let mut parts = vec![Part::new(
        "profile.field.added",
        json!({"field": spec.name}),
        message,
    )];
    let mut change = Finding::new(profile, Some(&spec.name), "added");
    if let Field::Window {
        bucket_seconds,
        keep,
    }
    | Field::BucketsByKey {
        bucket_seconds,
        keep,
        ..
    } = spec.field
    {
        let seconds = bucket_seconds.saturating_mul(keep);
        change.complete_after_seconds = Some(seconds);
        let message = format!("As a window it covers its whole span {seconds} s after that.");
        let params = json!({"seconds": seconds});
        parts.push(Part::new("profile.field.addedWindow", params, message));
    }
    change
        .says(Severity::Info, parts)
        .read_by(uses(&spec.name), false)
}

/// A field in both schemas: its life or its definition changed.
fn kept(
    profile: &str,
    was: &Spec,
    spec: &Spec,
    uses: &dyn Fn(&str) -> Vec<Value>,
) -> Option<Finding> {
    let change = |kind| Finding::new(profile, Some(&spec.name), kind);
    let readers = || uses(&spec.name);
    let field = || json!({"field": spec.name});
    Some(match (was.life, spec.life) {
        (Life::Active, Life::Active) => return changed(change, was, spec, readers),
        (Life::Active, Life::Deprecated) => change("deprecated")
            .says(
                Severity::Warn,
                [Part::new(
                    "profile.field.deprecated",
                    field(),
                    "Deprecated: stored values stay as they are and are no longer read.",
                )],
            )
            .read_by(readers(), true),
        (Life::Active | Life::Deprecated, Life::Drop) => {
            let mut drop = change("drop")
                .says(Severity::Warn, [Part::new(
                    "profile.field.dropped",
                    field(),
                    "Dropped: deleted from every stored profile at its next write. Needs a confirmation.",
                )])
                .read_by(readers(), true);
            drop.confirm = true;
            drop
        }
        (Life::Deprecated, Life::Active) => {
            let mut back = change("incompatible").says(Severity::Error, [Part::new(
                "profile.field.deprecatedBefore",
                field(),
                "Deprecated before: its stored values missed every event since and would be read as if complete.",
            )]);
            back.new_name();
            back
        }
        (Life::Drop, Life::Active) => added(profile, spec, uses),
        _ => return None,
    })
}

/// Same name, both active: a new type or other parameters.
fn changed(
    change: impl Fn(&'static str) -> Finding,
    was: &Spec,
    spec: &Spec,
    readers: impl Fn() -> Vec<Value>,
) -> Option<Finding> {
    let (kind, severity, parts) = match verdict(&was.field, &spec.field) {
        Verdict::Same => return None,
        Verdict::Compatible(notes) => ("compatible", Severity::Warn, notes),
        Verdict::Incompatible(why) => ("incompatible", Severity::Error, vec![why]),
    };
    let mut change = change(kind).says(severity, parts).read_by(readers(), false);
    if kind == "incompatible" {
        change.new_name();
    }
    change.old = serde_json::to_value(&was.field).ok();
    change.new = serde_json::to_value(&spec.field).ok();
    Some(change)
}

/// A new name that takes over a stored field (`renamedFrom`).
fn renamed(
    profile: &str,
    was: Option<&Spec>,
    spec: &Spec,
    uses: &dyn Fn(&str) -> Vec<Value>,
) -> Finding {
    let from = spec.renamed_from.clone().unwrap_or_default();
    let mut change = Finding::new(profile, Some(&spec.name), "renamed");
    change.from = Some(from.clone());
    change = rename_told(change, was, spec, &from);
    change.old = was.and_then(|w| serde_json::to_value(&w.field).ok());
    change.new = serde_json::to_value(&spec.field).ok();
    let readers = uses(&from);
    if readers.is_empty() {
        change.read_by(uses(&spec.name), false)
    } else {
        change.read_by(readers, true)
    }
}

/// What a rename says, by the life and definition of the field it takes over.
fn rename_told(mut change: Finding, was: Option<&Spec>, spec: &Spec, from: &str) -> Finding {
    let params = json!({"from": from, "field": spec.name});
    let read_old = Part::new(
        "profile.field.renamed",
        params.clone(),
        format!(
            "Renamed from '{from}': profiles read the stored '{from}' until their next write, which stores it as '{}'.",
            spec.name
        ),
    );
    match was.map(|w| (w.life, verdict(&w.field, &spec.field))) {
        None => change.says(Severity::Info, [read_old, Part::new(
            "profile.field.renamedUnknown",
            params,
            format!("The active release has no field '{from}'."),
        )]),
        Some((Life::Active, Verdict::Same)) => change.says(Severity::Info, [read_old]),
        Some((Life::Active, Verdict::Compatible(notes))) => {
            change.says(Severity::Warn, std::iter::once(read_old).chain(notes))
        }
        Some((Life::Active, Verdict::Incompatible(why))) => {
            change.new_name();
            let but = format!("Renamed from '{from}', but");
            change.says(Severity::Error, [Part::new("profile.field.renamedIncompatible", params, but), why])
        }
        Some(_) => change.says(Severity::Error, [Part::new(
            "profile.field.renamedLost",
            params,
            format!("Renamed from '{from}', which was deprecated or dropped: its values missed events."),
        )]),
    }
}

/// Gone from the schema without `drop`: stored values stay, unread.
fn removed(profile: &str, was: &Spec, uses: &dyn Fn(&str) -> Vec<Value>) -> Finding {
    let change = Finding::new(profile, Some(&was.name), "removed");
    let field = json!({"field": was.name});
    if was.life == Life::Deprecated {
        return change.says(
            Severity::Info,
            [Part::new(
                "profile.field.removedDeprecated",
                field,
                "Removed after it was deprecated: stored values stay, unread.",
            )],
        );
    }
    change
        .says(
            Severity::Warn,
            [Part::new(
                "profile.field.removed",
                field,
                "Removed: stored values stay and are no longer read, as if deprecated. Mark it \
             `deprecated: true` to say so, or `drop: true` to delete it.",
            )],
        )
        .read_by(uses(&was.name), true)
}
