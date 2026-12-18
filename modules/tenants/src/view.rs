//! A tenant as a whole, from the rows of all its aliases: the values the
//! tenant holds (or inherits), not those an alias sets for itself. Where
//! aliases disagree and the source cannot say why, the property is left out
//! and named under `conflicts`: a job must not guess.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::row::{TenantRow, TenantSource, TenantValue};

type Views = Arc<BTreeMap<String, Value>>;

/// The views of the last generation a node saw.
#[derive(Default)]
pub(crate) struct Cached(Mutex<Option<(Arc<str>, Views)>>);

impl Cached {
    /// The views of the source's current generation, built once per
    /// generation when the source names it.
    pub fn get(&self, source: &dyn TenantSource) -> Result<Views, String> {
        let Some(generation) = source.generation() else {
            return tenants(source).map(Arc::new);
        };
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, views)) = last.as_ref().filter(|(seen, _)| *seen == generation) {
            return Ok(Arc::clone(views));
        }
        let views = Arc::new(tenants(source)?);
        *last = Some((generation, Arc::clone(&views)));
        Ok(views)
    }
}

/// Every tenant of the source's current generation, by tenant key.
pub(crate) fn tenants(source: &dyn TenantSource) -> Result<BTreeMap<String, Value>, String> {
    // Each row with whether the source said where its values come from.
    let mut grouped: BTreeMap<String, Vec<(TenantRow, bool)>> = BTreeMap::new();
    let mut generation = String::new();
    for alias in source.aliases()? {
        let lookup = source.lookup(&alias)?;
        generation = lookup.generation.to_string();
        let Some(row) = lookup.row.filter(|r| r.withheld.is_none()) else {
            continue;
        };
        let mut row = (*row).clone();
        // Values the alias sets for itself say nothing about the tenant.
        let origins = lookup.origins.as_deref();
        if let Some(origins) = origins {
            row.values
                .retain(|key, _| origins.get(key).is_none_or(|o| o.level != "alias"));
        }
        let tenant = row.tenant.clone();
        grouped
            .entry(tenant)
            .or_default()
            .push((row, origins.is_some()));
    }
    let views = grouped.into_iter();
    Ok(views
        .map(|(tenant, rows)| (tenant, view(&rows, &generation)))
        .collect())
}

/// One tenant from the rows of its aliases (at least one).
fn view(rows: &[(TenantRow, bool)], generation: &str) -> Value {
    let mut values: BTreeMap<&str, Option<&TenantValue>> = BTreeMap::new();
    let mut conflicts: Vec<&str> = Vec::new();
    for (row, _) in rows {
        for (key, value) in &row.values {
            let seen = values.entry(key).or_insert(Some(value));
            if seen.is_some_and(|v| v != value) {
                *seen = None;
                conflicts.push(key);
            }
        }
    }
    // Absent in an alias of unknown origins, set in another: not surely the
    // tenant's (with origins, absent means the alias set its own value).
    for (key, value) in &mut values {
        let absent = |(r, known): &(TenantRow, bool)| !known && !r.values.contains_key(*key);
        if value.is_some() && rows.iter().any(absent) {
            *value = None;
            conflicts.push(key);
        }
    }
    let mut tenant = rows[0].0.clone();
    tenant.values = (values.into_iter())
        .filter_map(|(key, value)| Some((key.to_owned(), value?.clone())))
        .collect();
    let mut out = tenant.to_json(generation, None, None);
    let mut aliases: Vec<&str> = rows.iter().map(|(r, _)| r.alias.as_str()).collect();
    aliases.sort_unstable();
    conflicts.sort_unstable();
    conflicts.dedup();
    if let Some(object) = out.as_object_mut() {
        object.remove("alias");
        object.remove("origins");
        object.insert("aliases".into(), json!(aliases));
        object.insert("conflicts".into(), json!(conflicts));
    }
    out
}
