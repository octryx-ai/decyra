//! What `profile_read` puts out per profile: every active field of the
//! schema in `value` and its state in `fields`. A missing value is never
//! the field's empty value: `complete` counts since the profile began,
//! `partial` only since `since`, `absent` was never stored (`null`) or,
//! with `expire`, not written for that long.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::expire::expired;
use crate::schema::Schema;
use crate::spec::{SINCE, WRITTEN};

impl Schema {
    /// `(value, fields)` of a stored profile, as stored or as views
    /// (`derived`). A renamed field reads its old name until rewritten.
    /// Takes the stored profile: its values move, they are not copied.
    pub fn view(
        &self,
        profile: &str,
        stored: Value,
        derived: bool,
    ) -> Result<(Value, Value), String> {
        self.view_at(profile, stored, derived, None)
    }

    /// `view` at time `now` in the type's time unit, which decides what
    /// has expired; `None`: the clock.
    pub fn view_at(
        &self,
        profile: &str,
        stored: Value,
        derived: bool,
        now: Option<f64>,
    ) -> Result<(Value, Value), String> {
        let Value::Object(mut stored) = stored else {
            return Err("a profile must be an object".into());
        };
        let mut take = |key: &str| match stored.remove(key) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let (since, written) = (take(SINCE), take(WRITTEN));
        let specs = self.specs(profile)?;
        // The clock is read only when some field can expire.
        let now = match now {
            Some(now) => now,
            None if specs.iter().any(|s| s.limits.expire.is_some()) => self.clock(profile),
            None => 0.0,
        };
        let (mut value, mut fields) = (Map::new(), Map::new());
        for spec in specs.iter().filter(|s| s.is_active()) {
            let old = spec.renamed_from.as_deref();
            let found = (stored.remove_entry(spec.name.as_str()))
                .or_else(|| old.and_then(|old| stored.remove_entry(old)));
            let gone = |key: &str| expired(spec, &written, key, now);
            let (out, state) = match found {
                None => (Value::Null, json!({"state": "absent"})),
                Some((key, _)) if gone(&key) => (Value::Null, json!({"state": "absent"})),
                Some((key, raw)) if derived => {
                    let read = spec.field.read(&raw);
                    let out = read.map_err(|e| format!("field '{}': {e}", spec.name))?;
                    (out, state(since.get(&key)))
                }
                Some((key, raw)) => (raw, state(since.get(&key))),
            };
            value.insert(spec.name.clone(), out);
            fields.insert(spec.name.clone(), state);
        }
        Ok((Value::Object(value), Value::Object(fields)))
    }

    /// The states of a profile that is not stored: every field `absent`.
    pub fn absent(&self, profile: &str) -> Result<Value, String> {
        let specs = self.specs(profile)?;
        Ok(Value::Object(
            specs
                .iter()
                .filter(|s| s.is_active())
                .map(|s| (s.name.clone(), json!({"state": "absent"})))
                .collect(),
        ))
    }
}

impl Schema {
    /// Now in the time unit of profile type `profile`.
    #[allow(clippy::cast_precision_loss)]
    fn clock(&self, profile: &str) -> f64 {
        let per_second = self.options(profile).map_or(1, |o| o.per_second);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.map_or(0.0, |d| d.as_secs_f64()) * per_second as f64
    }
}

fn state(since: Option<&Value>) -> Value {
    match since {
        Some(since) => json!({"state": "partial", "since": since}),
        None => json!({"state": "complete"}),
    }
}
