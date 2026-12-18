//! The input contract of an entrypoint, applied to every event before its
//! pipeline runs: each named field is checked and normalized by its business
//! type; an invalid value is refused, dropped, emptied or kept as the field
//! says, and counted; fields the contract does not name are counted with a
//! guessed type and kept, dropped or refused.

use std::sync::Arc;

use decyra_engine::Event;
use decyra_model::entrypoint::{InputContract, OnInvalid, Unknown};
use decyra_sdk::{FieldType, Registry};
use serde_json::{Value, json};

use crate::fields::FieldCounts;

mod types;
use types::{check_form, field_type};

struct Rule {
    name: String,
    path: Vec<String>,
    kind: Arc<dyn FieldType>,
    required: bool,
    on_invalid: OnInvalid,
    normalize: bool,
    form: Option<String>,
}

impl Rule {
    /// The value checked, normalized or in the field's form.
    fn check(&self, value: &Value) -> Result<Value, String> {
        match &self.form {
            Some(form) => self.kind.convert(value, form),
            None => self.kind.check(value),
        }
    }
}

pub struct Contract {
    entrypoint: String,
    rules: Vec<Rule>,
    unknown: Unknown,
    /// Every field type, most specific first, for guessing.
    types: Vec<Arc<dyn FieldType>>,
    seen: Arc<FieldCounts>,
}

impl Contract {
    /// JSON Schema of a payload that meets the contract: each field with its
    /// type's schema and `x-decyra-type`, required fields, and no other
    /// fields when unknown ones are refused.
    pub fn schema(&self) -> Value {
        let mut root = json!({"type": "object"});
        for rule in &self.rules {
            let mut field = rule.kind.schema();
            field["x-decyra-type"] = json!(rule.kind.kind());
            place(&mut root, &rule.path, field, rule.required);
        }
        if matches!(self.unknown, Unknown::Reject) {
            close(&mut root);
        }
        root
    }

    pub fn compile(
        entrypoint: &str,
        spec: &InputContract,
        registry: &Registry,
        seen: Arc<FieldCounts>,
    ) -> Result<Self, String> {
        let mut rules = Vec::new();
        for (name, field) in &spec.fields {
            let kind = field_type(registry, name, field)?;
            check_form(name, kind.as_ref(), field)?;
            rules.push(Rule {
                name: name.clone(),
                path: name.split('.').map(str::to_owned).collect(),
                kind,
                required: field.required,
                on_invalid: field.on_invalid,
                normalize: field.normalize,
                form: field.form.clone(),
            });
        }
        let mut types: Vec<Arc<dyn FieldType>> = registry.fields().cloned().collect();
        types.sort_by_key(|t| std::cmp::Reverse(t.specificity()));
        Ok(Self {
            entrypoint: entrypoint.to_owned(),
            rules,
            unknown: spec.unknown,
            types,
            seen,
        })
    }

    /// Checks and normalizes `event.payload`; `Err` refuses the event.
    pub fn apply(&self, event: &mut Event) -> Result<(), String> {
        let mut notes = Vec::new();
        for rule in &self.rules {
            let Some(slot) = at(&mut event.payload, &rule.path).filter(|v| !v.is_null()) else {
                if rule.required {
                    return Err(format!("input '{}' is missing", rule.name));
                }
                continue;
            };
            let why = match rule.check(slot) {
                Ok(value) => {
                    if rule.normalize {
                        *slot = value;
                    }
                    continue;
                }
                Err(why) => why,
            };
            let action = self.invalid(rule, &why)?;
            match rule.on_invalid {
                OnInvalid::Empty => *slot = Value::Null,
                OnInvalid::Drop => remove(&mut event.payload, &rule.path),
                OnInvalid::Raw | OnInvalid::Reject => {}
            }
            notes.push(json!({"field": rule.name, "problem": why, "action": action}));
        }
        self.unknown_fields(&mut event.payload)?;
        if !notes.is_empty() {
            event.meta.insert("input".into(), json!({ "notes": notes }));
        }
        Ok(())
    }

    /// Counts the invalid value of `rule` by what happens to it; `Err`
    /// when that refuses the event.
    fn invalid(&self, rule: &Rule, why: &str) -> Result<&'static str, String> {
        let action = match rule.on_invalid {
            OnInvalid::Reject => "rejected",
            OnInvalid::Drop => "dropped",
            OnInvalid::Empty => "emptied",
            OnInvalid::Raw => "kept",
        };
        (self.seen.invalid).record(&self.entrypoint, &rule.name, action);
        if rule.on_invalid == OnInvalid::Reject {
            return Err(format!("input '{}': {why}", rule.name));
        }
        Ok(action)
    }

    fn unknown_fields(&self, payload: &mut Value) -> Result<(), String> {
        let mut leaves = Vec::new();
        leaf_paths(payload, String::new(), &mut leaves);
        let named = |path: &str| {
            self.rules
                .iter()
                .any(|r| r.name == path || r.name.starts_with(&format!("{path}.")))
        };
        for (path, value) in leaves.into_iter().filter(|(p, _)| !named(p)) {
            (self.seen.unknown).record(&self.entrypoint, &path, self.guess(&value));
            match self.unknown {
                Unknown::Keep => {}
                Unknown::Drop => {
                    let parts: Vec<String> = path.split('.').map(str::to_owned).collect();
                    remove(payload, &parts);
                }
                Unknown::Reject => return Err(format!("input '{path}' is not in the contract")),
            }
        }
        Ok(())
    }

    /// The most specific type that accepts `value`.
    fn guess(&self, value: &Value) -> &'static str {
        self.types
            .iter()
            .find(|t| t.check(value).is_ok())
            .map_or("unknown", |t| t.kind())
    }

    /// Values of sensitive fields in `payload` and how records show them.
    pub fn masks(&self, payload: &Value) -> Vec<Masked> {
        let mut payload = payload.clone();
        self.rules
            .iter()
            .filter(|r| r.kind.sensitive())
            .filter_map(|r| {
                let value = at(&mut payload, &r.path)?.clone();
                (!value.is_null()).then(|| (value.clone(), r.kind.mask(&value)))
            })
            .collect()
    }
}

fn at<'a>(payload: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    path.iter()
        .try_fold(payload, |v, key| v.as_object_mut()?.get_mut(key))
}

/// Every non-object value by dot path (lists are values).
fn leaf_paths(value: &Value, prefix: String, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                leaf_paths(inner, path, out);
            }
        }
        _ if !prefix.is_empty() => out.push((prefix, value.clone())),
        _ => {}
    }
}

fn remove(payload: &mut Value, path: &[String]) {
    if let Some((last, parents)) = path.split_last()
        && let Some(Value::Object(map)) = at(payload, parents)
    {
        map.remove(last);
    }
}

/// A sensitive value and how records show it.
pub type Masked = (Value, Value);

/// Replaces every value equal to a masked one, anywhere in `value`.
pub fn mask(value: &mut Value, masks: &[Masked]) {
    if let Some((_, shown)) = masks.iter().find(|(original, _)| original == value) {
        *value = shown.clone();
        return;
    }
    match value {
        Value::Array(items) => items.iter_mut().for_each(|v| mask(v, masks)),
        Value::Object(map) => map.values_mut().for_each(|v| mask(v, masks)),
        _ => {}
    }
}

/// Puts `field` at `path` below `object`, creating objects on the way.
fn place(object: &mut Value, path: &[String], field: Value, required: bool) {
    let Some((name, rest)) = path.split_first() else {
        return;
    };
    if required {
        let list = object["required"].as_array_mut();
        match list {
            Some(list) if !list.contains(&json!(name)) => list.push(json!(name)),
            Some(_) => {}
            None => object["required"] = json!([name]),
        }
    }
    let properties = &mut object["properties"][name.as_str()];
    if rest.is_empty() {
        *properties = field;
    } else {
        if properties.is_null() {
            *properties = json!({"type": "object"});
        }
        place(properties, rest, field, required);
    }
}

/// No properties besides the named ones, at every level.
fn close(object: &mut Value) {
    if object["type"] == "object" {
        object["additionalProperties"] = json!(false);
        if let Some(properties) = object["properties"].as_object_mut() {
            properties.values_mut().for_each(close);
        }
    }
}
