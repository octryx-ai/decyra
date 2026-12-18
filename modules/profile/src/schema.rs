//! Profile types and their fields, from a JSON or YAML file in the bundle:
//! `{"<profile>": {"<field>": {"type": "counter"}, …}, …}`, or documented
//! as `{"<profile>": {"description", "key", "expire", "timeUnit", "fields":
//! {…}}}`. Merging into a stored profile is in `stored.rs`, what reads put
//! out in `view.rs`, lifetimes and time units in `limits.rs`.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU64;

use decyra_sdk::profile_schema::{self, Problem};
use serde_json::{Map, Value};

use crate::fields::Field;
use crate::limits::TypeOptions;
use crate::spec::Spec;

pub struct Schema(HashMap<String, Type>);

/// One profile type: its fields and options.
struct Type {
    specs: Vec<Spec>,
    options: TypeOptions,
}

impl Schema {
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: Value = serde_json::from_str(text).map_err(|e| format!("profile schema: {e}"))?;
        Self::from_value(&raw)
    }

    /// The schema file `path` of the bundle: YAML or JSON by its extension;
    /// a problem names the file and, in YAML, its line.
    pub fn of_file(path: &str, text: &str) -> Result<Self, String> {
        let raw = decyra_sdk::data_file::parse(path, text)
            .map_err(|e| format!("profile schema '{path}': {e}"))?;
        Self::build(&raw).map_err(
            |p| match decyra_sdk::data_file::position(path, text, &p.path) {
                Some(at) => format!(
                    "profile schema '{path}': {} at line {} column {}",
                    p.message, at.line, at.column
                ),
                None => format!("profile schema '{path}': {}", p.message),
            },
        )
    }

    /// From a schema document, e.g. one the workbench compares.
    pub fn from_value(raw: &Value) -> Result<Self, String> {
        Self::build(raw).map_err(|p| p.message)
    }

    fn build(raw: &Value) -> Result<Self, Problem> {
        let raw = raw.as_object().ok_or_else(|| {
            Problem::new("", "profile schema: must be an object of profile types")
        })?;
        let mut profiles = HashMap::new();
        for (profile, value) in raw {
            profiles.insert(profile.clone(), profile_type(profile, value)?);
        }
        Ok(Self(profiles))
    }

    /// Profile types by name, with their fields.
    pub fn profiles(&self) -> impl Iterator<Item = (&String, &[Spec])> {
        self.0.iter().map(|(name, t)| (name, t.specs.as_slice()))
    }

    pub(crate) fn specs(&self, profile: &str) -> Result<&[Spec], String> {
        Ok(&self.of(profile)?.specs)
    }

    /// `expire` and `timeUnit` of profile type `profile`.
    pub fn options(&self, profile: &str) -> Result<TypeOptions, String> {
        Ok(self.of(profile)?.options)
    }

    /// Without `ttlSeconds` a held entry lives as long as the longest
    /// `expire` of its profile types: some type needs one.
    pub(crate) fn held_ttl_known(&self, given: bool) -> Result<(), String> {
        let expires = self.0.values().any(|t| t.options.expire.is_some());
        if given || expires {
            Ok(())
        } else {
            Err("ttlSeconds: needed when no profile type has expire".into())
        }
    }

    /// `ttl`, else the longest `expire` of `profiles` in seconds; every
    /// one needs it then.
    pub(crate) fn held_ttl<'p>(
        &self,
        ttl: Option<NonZeroU64>,
        profiles: impl Iterator<Item = &'p str>,
    ) -> Result<NonZeroU64, String> {
        if let Some(ttl) = ttl {
            return Ok(ttl);
        }
        let mut longest = None;
        for profile in profiles {
            let Some(expire) = self.options(profile)?.expire else {
                return Err(format!(
                    "ttlSeconds: profile type '{profile}' has no expire"
                ));
            };
            longest = longest.max(NonZeroU64::new(expire));
        }
        longest.ok_or_else(|| "ttlSeconds: no profile type to take expire from".into())
    }

    fn of(&self, profile: &str) -> Result<&Type, String> {
        (self.0.get(profile)).ok_or_else(|| format!("unknown profile type '{profile}'"))
    }

    /// Every field that is merged, at its empty value: a new profile.
    pub fn empty(&self, profile: &str) -> Result<Value, String> {
        let specs = self.specs(profile)?;
        Ok(Value::Object(
            specs
                .iter()
                .filter(|s| s.is_merged())
                .map(|s| (s.name.clone(), s.field.empty()))
                .collect(),
        ))
    }

    /// Merges two contributions field by field; what is not merged
    /// (unknown, computed, deprecated or dropped fields) is left out.
    pub fn merge(&self, profile: &str, a: &Value, b: &Value) -> Result<Value, String> {
        let (a, b) = (as_map(a)?, as_map(b)?);
        let mut out = Map::new();
        for spec in self.specs(profile)?.iter().filter(|s| s.is_merged()) {
            let name = &spec.name;
            let merged = match (a.get(name), b.get(name)) {
                (Some(x), Some(y)) => spec
                    .merge(x, y)
                    .map_err(|e| format!("field '{name}': {e}"))?,
                (Some(x), None) | (None, Some(x)) => x.clone(),
                (None, None) => continue,
            };
            out.insert(name.clone(), merged);
        }
        Ok(Value::Object(out))
    }

    /// What a job writes as a whole (`mode: replace`): the fields of the
    /// schema, computed ones included, dropped ones not.
    pub fn select(&self, profile: &str, value: &Value) -> Result<Value, String> {
        let value = as_map(value)?;
        let specs = self.specs(profile)?;
        Ok(Value::Object(
            specs
                .iter()
                .filter(|s| s.life != crate::spec::Life::Drop)
                .filter_map(|s| value.get(&s.name).map(|v| (s.name.clone(), v.clone())))
                .collect(),
        ))
    }
}

/// The fields of profile type `profile`, in either form, and its options;
/// documentation keys are checked and left out.
fn profile_type(profile: &str, value: &Value) -> Result<Type, Problem> {
    profile_schema::check_type(profile, value)?;
    let documented = profile_schema::is_documented(value);
    let options = TypeOptions::parse(value.as_object().filter(|_| documented))
        .map_err(|e| Problem::new(profile, format!("profile '{profile}': {e}")))?;
    let fields = profile_schema::fields(value).ok_or_else(|| {
        Problem::new(
            profile,
            format!("profile '{profile}': must be an object of fields"),
        )
    })?;
    let base = if documented {
        format!("{profile}.fields")
    } else {
        profile.to_owned()
    };
    let mut parsed = Vec::with_capacity(fields.len());
    for (name, spec) in fields {
        let spec = Spec::parse(name, spec.clone(), options.per_second).map_err(|e| {
            Problem::new(
                format!("{base}.{name}"),
                format!("profile '{profile}' field '{name}': {e}"),
            )
        })?;
        parsed.push(spec);
    }
    renames(profile, &parsed).map_err(|e| Problem::new(profile, e))?;
    let ids = parsed
        .iter()
        .filter(|s| matches!(s.field, Field::EventIds { .. }));
    if ids.count() > 1 {
        let message = format!("profile '{profile}': at most one field of type eventIds");
        return Err(Problem::new(profile, message));
    }
    Ok(Type {
        specs: parsed,
        options,
    })
}

/// A renamed field's old name is no field of the profile any more, and
/// only one field takes it over.
fn renames(profile: &str, specs: &[Spec]) -> Result<(), String> {
    let names: HashSet<&str> = specs.iter().map(|s| s.name.as_str()).collect();
    let mut taken = HashSet::new();
    for spec in specs {
        let Some(old) = spec.renamed_from.as_deref() else {
            continue;
        };
        if names.contains(old) {
            return Err(format!(
                "profile '{profile}' field '{}': renamedFrom '{old}', which is still a field",
                spec.name
            ));
        }
        if !taken.insert(old) {
            return Err(format!(
                "profile '{profile}': two fields are renamed from '{old}'"
            ));
        }
    }
    Ok(())
}

pub(crate) fn as_map(value: &Value) -> Result<&Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| "a profile must be an object".to_owned())
}
