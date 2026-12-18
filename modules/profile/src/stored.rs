//! A contribution merged into a stored profile. Nothing is filled in
//! afterwards and nothing is deleted silently: a field the stored profile
//! lacks starts at this write and remembers when (`_since`), a deprecated,
//! computed or unknown field stays as stored, only `drop` removes one, and
//! a field with `expire` not written for that long (`expire.rs`).

use serde_json::{Map, Value};

use crate::expire::Written;
use crate::schema::{Schema, as_map};
use crate::spec::{Life, SINCE, Spec};

impl Schema {
    /// `fields` merged into `stored` (`None`: a new profile, which starts
    /// with every field). `time` is the contribution's time.
    pub fn apply(
        &self,
        profile: &str,
        stored: Option<&Value>,
        fields: &Value,
        time: &Value,
    ) -> Result<Value, String> {
        let specs = self.specs(profile)?;
        let Some(stored) = stored else {
            let mut fresh = self.merge(profile, &self.empty(profile)?, fields)?;
            if let Value::Object(out) = &mut fresh {
                Written::started(specs, time).put(out);
            }
            return Ok(fresh);
        };
        let contribution = as_map(fields)?;
        let mut out = as_map(stored)?.clone();
        let mut since = match out.remove(SINCE) {
            Some(Value::Object(since)) => since,
            _ => Map::new(),
        };
        let mut written = Written::take(&mut out, time);
        for spec in specs {
            if spec.life == Life::Drop {
                out.remove(&spec.name);
                since.remove(&spec.name);
            }
            if !spec.is_merged() {
                continue;
            }
            rename(&mut out, (&mut since, &mut written), spec);
            let part = contribution.get(&spec.name);
            field(spec, (part, time), &mut out, (&mut since, &mut written))?;
        }
        if !since.is_empty() {
            out.insert(SINCE.into(), Value::Object(since));
        }
        written.put(&mut out);
        Ok(Value::Object(out))
    }
}

/// One merged field of the stored profile `out` with its part of the
/// contribution at `time`.
fn field(
    spec: &Spec,
    (part, time): (Option<&Value>, &Value),
    out: &mut Map<String, Value>,
    (since, written): (&mut Map<String, Value>, &mut Written),
) -> Result<(), String> {
    let name = &spec.name;
    if written.gone(spec, out.contains_key(name)) {
        // Expired: dropped, or started again by this contribution.
        out.remove(name);
        since.remove(name);
        if let Some(part) = part {
            written.touch(spec, true);
            out.insert(name.clone(), merge(spec, &spec.field.empty(), part)?);
        }
        return Ok(());
    }
    let current = out.remove(name).unwrap_or_else(|| {
        since.insert(name.clone(), time.clone());
        spec.field.empty()
    });
    let merged = match part {
        Some(part) => merge(spec, &current, part)?,
        None => current,
    };
    written.touch(spec, part.is_some());
    out.insert(name.clone(), merged);
    Ok(())
}

fn merge(spec: &Spec, current: &Value, part: &Value) -> Result<Value, String> {
    (spec.merge(current, part)).map_err(|e| format!("field '{}': {e}", spec.name))
}

/// A field still stored under its old name moves to the new one, with its
/// `_since` and `_written`; when both are stored, the old one stays as it is.
fn rename(
    out: &mut Map<String, Value>,
    (since, written): (&mut Map<String, Value>, &mut Written),
    spec: &Spec,
) {
    let Some(old) = &spec.renamed_from else {
        return;
    };
    if out.contains_key(&spec.name) {
        return;
    }
    if let Some(value) = out.remove(old) {
        out.insert(spec.name.clone(), value);
        if let Some(time) = since.remove(old) {
            since.insert(spec.name.clone(), time);
        }
        written.rename(old, &spec.name);
    }
}
