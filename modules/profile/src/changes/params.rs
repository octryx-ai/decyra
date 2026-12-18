//! Whether a field definition can change in place. Another type, bucket
//! size, scale, link shape, outcome, attribute or sum list, or `byId` would mix old and new values silently; sizes
//! and lifetimes may change, with a warning what it costs.

use serde_json::{Map, Value, json};

use super::Part;
use crate::fields::Field;

pub(super) enum Verdict {
    Same,
    /// Correct, but lossy or slow; what it costs, one note per parameter.
    Compatible(Vec<Part>),
    Incompatible(Part),
}

pub(super) fn verdict(old: &Field, new: &Field) -> Verdict {
    let (Ok(Value::Object(old)), Ok(Value::Object(new))) =
        (serde_json::to_value(old), serde_json::to_value(new))
    else {
        return Verdict::Incompatible(Part::new(
            "profile.field.uncomparable",
            json!({}),
            "the definition cannot be compared",
        ));
    };
    if let Some(why) = type_changed(&old, &new) {
        return Verdict::Incompatible(why);
    }
    let mut notes = Vec::new();
    // Options left out when off (`byId`, `attributes`) appear on one side only.
    let names = old
        .keys()
        .chain(new.keys().filter(|k| !old.contains_key(*k)));
    for name in names.filter(|name| *name != "type") {
        let before = old.get(name).unwrap_or(&Value::Null);
        let after = new.get(name).unwrap_or(&Value::Null);
        if before == after {
            continue;
        }
        let note = if name == "rowOrder" {
            Ok(row_order(before, after))
        } else {
            note(name, before, after)
        };
        match note {
            Ok(note) => notes.push(note),
            Err(why) => return Verdict::Incompatible(why),
        }
    }
    if notes.is_empty() {
        Verdict::Same
    } else {
        Verdict::Compatible(notes)
    }
}

fn type_changed(old: &Map<String, Value>, new: &Map<String, Value>) -> Option<Part> {
    if old.get("type") == new.get("type") {
        return None;
    }
    let kind = |m: &Map<String, Value>| {
        m.get("type")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned()
    };
    let (from, to) = (kind(old), kind(new));
    let message = format!("the type changes from {from} to {to}.");
    let params = json!({"from": from, "to": to});
    Some(Part::new("profile.field.typeChanged", params, message))
}

/// The cost of one parameter change, or why it cannot change in place.
fn note(name: &str, before: &Value, after: &Value) -> Result<Part, Part> {
    let change = format!("{name} {before} → {after}");
    let params = json!({"param": name, "old": before, "new": after});
    if matches!(
        name,
        "bucketSeconds" | "scale" | "stats" | "outcomes" | "attributes" | "sums" | "byId"
    ) {
        let message = format!("{change} would mix stored and new values.");
        return Err(Part::new("profile.param.mixes", params, message));
    }
    // A cap or span added where there was none makes it smaller.
    let smaller = match (before.as_f64(), after.as_f64()) {
        (Some(before), Some(after)) => after < before,
        (before, after) => before.is_none() && after.is_some(),
    };
    let (code, cost) = match (name, smaller) {
        ("limit", true) => (
            "profile.param.limitLower",
            "profiles above the new limit switch to an estimate at their next write",
        ),
        ("limit", false) => (
            "profile.param.limitHigher",
            "profiles already estimated stay estimated",
        ),
        ("keepSeconds" | "closedKeepSeconds" | "maxAgeSeconds", true) => (
            "profile.param.keepShorter",
            "entries expire earlier, at the next write",
        ),
        ("keepSeconds" | "closedKeepSeconds" | "maxAgeSeconds", false) => (
            "profile.param.keepLonger",
            "entries that expired already do not come back",
        ),
        (_, true) => (
            "profile.param.smaller",
            "stored profiles are cut to the new size at their next write (lossy)",
        ),
        (_, false) => (
            "profile.param.larger",
            "grows only with new events; what the old size left out stays missing",
        ),
    };
    Ok(Part::new(code, params, format!("{change}: {cost}.")))
}

/// Only the order of the rows changes, not what they hold.
fn row_order(before: &Value, after: &Value) -> Part {
    let change = format!("rowOrder {before} → {after}");
    let params = json!({"param": "rowOrder", "old": before, "new": after});
    let cost = if after.as_str() == Some("created") {
        "rows stored before have no creation time and stay after the rows created from now on, by key"
    } else {
        "creation times are dropped at the next write; rows order by key"
    };
    Part::new(
        "profile.param.rowOrder",
        params,
        format!("{change}: {cost}."),
    )
}
