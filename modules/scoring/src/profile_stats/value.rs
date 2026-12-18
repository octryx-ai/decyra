//! What one spec of the block `profile_stats` yields per event: the profile
//! value at its path, the field in it, and the aggregate — the very
//! functions the profile module registers for scripts, so a script step and
//! the block agree bit for bit.

use decyra_module_profile::script::{
    DAY, DEFAULT_SCALE, age, count_share, distinct_count, key as key_of, number, rate, share,
    since, window, zscore,
};
use decyra_sdk::{Eval, Table, Template};
use rhai::{Array, Dynamic, INT};

use super::plan::{Compiled, Op};
use crate::fields::steps::left;
use crate::tables::Fallible;

impl Compiled {
    /// The aggregate of one event; `None` when the profile or the field is
    /// missing, or when the aggregate has no value (`()`).
    pub(super) fn value(
        &self,
        profiles: &Dynamic,
        t: f64,
        ev: &mut Eval<'_>,
    ) -> Fallible<Option<Dynamic>> {
        let profile = at(profiles, self.profile.parts());
        if matches!(self.op, Op::Known) {
            return Ok(Some(Dynamic::from_bool(profile.is_some())));
        }
        let Some(field) = self
            .op
            .field()
            .and_then(|name| profile.as_ref().and_then(|p| member(p, name)))
        else {
            return Ok(None);
        };
        let value = self.op.aggregate(field, t, ev)?;
        Ok(Some(value).filter(|value| !value.is_unit()))
    }
}

impl Op<Template> {
    /// The aggregate of a field that is there; `()` when it has none.
    fn aggregate(&self, field: Dynamic, t: f64, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let now = Dynamic::from_float(t);
        Ok(match self {
            Self::WindowSum { seconds, .. } => window(field, now, Dynamic::from_float(*seconds)),
            Self::Distinct { .. } => distinct_count(field),
            Self::Rate { key, of, .. } => rate(field, names(&ev.value(key)?, of)),
            Self::Since { .. } => since(field, now),
            Self::Age { .. } => age(&field, &now, DAY),
            Self::Zscore { value, .. } => zscore(&ev.value(value)?, &field, DEFAULT_SCALE),
            Self::Lookup {
                key,
                key_left,
                index,
                ..
            } => lookup(&field, &ev.value(key)?, *key_left, *index),
            Self::Count { .. } => scalar(field),
            Self::Number { .. } => number(field),
            Self::Share { value, .. } => share(field, ev.value(value)?),
            Self::CountShare { value, .. } => count_share(field, ev.value(value)?),
            // `known` reads no field and is answered before this point.
            Self::Known => Dynamic::UNIT,
        })
    }
}

/// The value at a dot path: a part names a member of a record or, when the
/// value is a list, an index; `None` when a part is missing or is `()`.
fn at(value: &Dynamic, parts: &[String]) -> Option<Dynamic> {
    let mut value = value.clone();
    for part in parts {
        value = step(&value, part)?;
    }
    Some(value)
}

fn step(value: &Dynamic, part: &str) -> Option<Dynamic> {
    let found = if let Some(table) = value.read_lock::<Table>() {
        if table.slots().is_some() {
            table.get(part)
        } else {
            table.at(part.parse::<INT>().ok()?)?
        }
    } else if let Some(map) = value.read_lock::<rhai::Map>() {
        map.get(part)?.clone()
    } else {
        let items = value.read_lock::<rhai::Array>()?;
        let index = usize::try_from(part.parse::<INT>().ok()?).ok()?;
        items.get(index)?.clone()
    };
    (!found.is_unit()).then_some(found)
}

/// A member of a record; `None` when the value is no record, has no such
/// member or the member is `()` (a profile field that was never stored).
fn member(record: &Dynamic, name: &str) -> Option<Dynamic> {
    let found = if let Some(table) = record.read_lock::<Table>() {
        table.slots().map(|_| table.get(name))?
    } else {
        record.read_lock::<rhai::Map>()?.get(name)?.clone()
    };
    (!found.is_unit()).then_some(found)
}

/// The names of a rate: the key and the names `of` adds.
fn names(key: &Dynamic, of: &[String]) -> Array {
    let mut all = vec![key.clone()];
    all.extend(of.iter().map(|name| Dynamic::from(name.clone())));
    all
}

/// The value of a record at `key` — with `key_left` its first characters,
/// for partner keys that are stored truncated, and with `index` an element
/// of a list value — as a number or a boolean; `()` for anything else.
fn lookup(
    field: &Dynamic,
    key: &Dynamic,
    key_left: Option<usize>,
    index: Option<usize>,
) -> Dynamic {
    let Some(name) = key_of(key) else {
        return Dynamic::UNIT;
    };
    let name = key_left.map_or_else(|| name.clone(), |n| left(&name, n));
    let Some(found) = member(field, &name) else {
        return Dynamic::UNIT;
    };
    let found = match index {
        Some(index) => element(&found, index).unwrap_or(Dynamic::UNIT),
        None => found,
    };
    scalar(found)
}

/// Element `index` of a list (a list table or a script array).
fn element(value: &Dynamic, index: usize) -> Option<Dynamic> {
    let index = INT::try_from(index).ok()?;
    if let Some(table) = value.read_lock::<Table>() {
        return table.at(index);
    }
    let items = value.read_lock::<rhai::Array>()?;
    items.get(usize::try_from(index).ok()?).cloned()
}

/// A number or a boolean; `()` for anything else.
fn scalar(value: Dynamic) -> Dynamic {
    if value.as_int().is_ok() || value.as_float().is_ok() || value.as_bool().is_ok() {
        value
    } else {
        Dynamic::UNIT
    }
}
