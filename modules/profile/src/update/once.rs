//! Contributions with an `eventId`: applied at most once per profile. The
//! profile's `eventIds` field holds the ids applied so far; a contribution
//! whose id is there is skipped, the others are merged and their ids added
//! to that field in the same write, which is conditional on the version
//! read. A redelivered event therefore never counts twice, also when two
//! updaters take it at the same time: the second one's write fails its
//! condition, it reads again and finds the id.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::Change;
use crate::fields::Field;
use crate::py;
use crate::schema::Schema;

/// A contribution that carries an `eventId`.
pub(crate) struct Once {
    pub id: String,
    pub fields: Value,
    pub time: Value,
}

/// What one write of a profile applies.
pub(super) struct Plan {
    pub fields: Value,
    pub time: Value,
    /// Contributions left out: applied before, or named twice.
    pub skipped: usize,
    /// Nothing is left to write.
    pub idle: bool,
}

/// The `eventId` of a change (a number becomes its text), if any.
pub(super) fn event_id(change: &Value) -> Result<Option<String>, String> {
    match change.get("eventId") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) if !id.is_empty() => Ok(Some(id.clone())),
        Some(Value::Number(id)) => Ok(Some(id.to_string())),
        Some(other) => Err(format!("eventId must be a text or a number, got {other}")),
    }
}

/// The change without what `stored` (the profile's stored value) already
/// applied, with the ids of the rest added to its `eventIds` field.
pub(super) fn plan(
    schema: &Schema,
    change: &Change,
    stored: Option<&Value>,
) -> Result<Plan, String> {
    let mut plan = Plan {
        fields: change.fields.clone(),
        time: change.time.clone(),
        skipped: 0,
        idle: false,
    };
    if change.once.is_empty() {
        return Ok(plan);
    }
    let profile = change.profile.as_str();
    let field = ids_field(schema, profile)?;
    let none = Map::new();
    let applied = (stored.and_then(|s| s.get(field)))
        .and_then(Value::as_object)
        .unwrap_or(&none);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut ids = Map::new();
    for once in &change.once {
        if applied.contains_key(&once.id) || !seen.insert(&once.id) {
            plan.skipped += 1;
            continue;
        }
        plan.fields = schema.merge(profile, &plan.fields, &once.fields)?;
        plan.time = py::high(&plan.time, &once.time);
        ids.insert(once.id.clone(), once.time.clone());
    }
    plan.idle = ids.is_empty() && !change.plain;
    let ids = json!({ field: ids });
    plan.fields = schema.merge(profile, &plan.fields, &ids)?;
    Ok(plan)
}

/// The name of the profile type's active `eventIds` field.
fn ids_field<'a>(schema: &'a Schema, profile: &str) -> Result<&'a str, String> {
    let specs = schema.specs(profile)?;
    (specs.iter())
        .find(|s| s.is_merged() && matches!(s.field, Field::EventIds { .. }))
        .map(|s| s.name.as_str())
        .ok_or_else(|| {
            format!("profile type '{profile}' has no field of type eventIds; eventId needs one")
        })
}
