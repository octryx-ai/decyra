//! `expire` of a field: a field not written for that long reads as absent
//! and is dropped at the next write. A stored profile keeps per such field
//! the latest contribution time that wrote it (`_written`); the entry stays
//! when the field is dropped, so that a later contribution starts the
//! field again as new (complete, not partial). A field without a time yet
//! (stored before it had `expire`) counts from the next write. Without a
//! number `time` nothing expires.

use serde_json::{Map, Value};

use crate::spec::{Spec, WRITTEN};

/// The `_written` times of one profile during one write at `time`.
pub(crate) struct Written {
    times: Map<String, Value>,
    time: Value,
}

impl Written {
    /// Taken out of the stored profile `out`.
    pub fn take(out: &mut Map<String, Value>, time: &Value) -> Self {
        let times = match out.remove(WRITTEN) {
            Some(Value::Object(times)) => times,
            _ => Map::new(),
        };
        Self {
            times,
            time: time.clone(),
        }
    }

    /// A new profile: every field with `expire` starts at `time`.
    pub fn started(specs: &[Spec], time: &Value) -> Self {
        let mut written = Self::take(&mut Map::new(), time);
        for spec in specs.iter().filter(|s| s.is_merged()) {
            written.touch(spec, false);
        }
        written
    }

    /// Whether the field has expired at this write, or was dropped as
    /// expired before (`present` false while it has a time).
    #[allow(clippy::cast_precision_loss)]
    pub fn gone(&self, spec: &Spec, present: bool) -> bool {
        let (Some(expire), Some(now)) = (spec.limits.expire, self.time.as_f64()) else {
            return false;
        };
        let at = self.times.get(&spec.name).and_then(Value::as_f64);
        at.is_some_and(|at| !present || now - at >= expire as f64)
    }

    /// The field was written by this contribution (`part`), or is kept:
    /// then a field without a time starts counting now.
    pub fn touch(&mut self, spec: &Spec, part: bool) {
        if spec.limits.expire.is_none() {
            self.times.remove(&spec.name);
            return;
        }
        let Some(now) = self.time.as_f64() else {
            return;
        };
        let before = self.times.get(&spec.name).and_then(Value::as_f64);
        if before.is_none() || (part && before.is_some_and(|at| at < now)) {
            self.times.insert(spec.name.clone(), self.time.clone());
        }
    }

    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(time) = self.times.remove(old) {
            self.times.insert(new.to_owned(), time);
        }
    }

    pub fn put(self, out: &mut Map<String, Value>) {
        if !self.times.is_empty() {
            out.insert(WRITTEN.into(), Value::Object(self.times));
        }
    }
}

/// Whether field `spec`, stored under `key`, has not been written for its
/// `expire` at `now` (in the type's time unit).
#[allow(clippy::cast_precision_loss)]
pub(crate) fn expired(spec: &Spec, times: &Map<String, Value>, key: &str, now: f64) -> bool {
    let Some(expire) = spec.limits.expire else {
        return false;
    };
    let at = times.get(key).and_then(Value::as_f64);
    at.is_some_and(|at| now - at >= expire as f64)
}
