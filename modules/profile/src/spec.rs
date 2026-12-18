//! One field of a profile schema with its life: `deprecated` (stays in
//! stored profiles, no longer read), `drop` (removed at the next write) and
//! `renamedFrom` (the stored old value is read until the profile is
//! rewritten, then kept under the new name), and its lifetime and age
//! limits (`limits.rs`). See docs/concepts/profiles.md.

use serde_json::{Map, Value};

use crate::fields::Field;
use crate::limits::Limits;

/// In a stored profile: when fields that came later started, `{field: time}`.
pub const SINCE: &str = "_since";

/// In a stored profile: when each field with `expire` was last written.
pub const WRITTEN: &str = "_written";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    Active,
    Deprecated,
    Drop,
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub name: String,
    pub field: Field,
    pub life: Life,
    pub renamed_from: Option<String>,
    pub limits: Limits,
}

impl Spec {
    /// Field `name` of a type that counts `per_second` times per second.
    pub fn parse(name: &str, spec: Value, per_second: i64) -> Result<Self, String> {
        if name == SINCE || name == WRITTEN {
            return Err(format!("the field name '{name}' is reserved"));
        }
        let Value::Object(mut map) = spec else {
            return Err("a field must be an object".into());
        };
        // Documentation keys describe the schema file; no computation reads them.
        decyra_sdk::profile_schema::take_docs(&mut map)?;
        let life = match (flag(&mut map, "deprecated")?, flag(&mut map, "drop")?) {
            (true, true) => return Err("deprecated and drop exclude each other".into()),
            (true, false) => Life::Deprecated,
            (false, true) => Life::Drop,
            (false, false) => Life::Active,
        };
        let renamed_from = match map.remove("renamedFrom") {
            None => None,
            Some(Value::String(old)) if !old.is_empty() && old != name => Some(old),
            Some(other) => return Err(format!("renamedFrom must name another field, not {other}")),
        };
        let limits = Limits::take(&mut map, per_second)?;
        let field: Field = serde_json::from_value(Value::Object(map)).map_err(|e| e.to_string())?;
        field.check()?;
        Ok(Self {
            name: name.to_owned(),
            field,
            life,
            renamed_from,
            limits,
        })
    }

    /// Two values of the field merged, then kept within its age limits.
    pub fn merge(&self, a: &Value, b: &Value) -> Result<Value, String> {
        let merged = self.field.merge(a, b)?;
        Ok(self.limits.apply(&self.field, merged))
    }

    pub fn is_active(&self) -> bool {
        self.life == Life::Active
    }

    /// Merged from contributions: active and not computed.
    pub fn is_merged(&self) -> bool {
        self.is_active() && !self.field.is_computed()
    }
}

fn flag(map: &mut Map<String, Value>, key: &str) -> Result<bool, String> {
    match map.remove(key) {
        None | Some(Value::Bool(false)) => Ok(false),
        Some(Value::Bool(true)) => Ok(true),
        Some(other) => Err(format!("{key} must be true or false, got {other}")),
    }
}
