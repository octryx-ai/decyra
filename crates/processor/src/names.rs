//! An entrypoint's `names` and `set`, applied to the payload before the
//! schema, the input contract, the tenant field and routing read it: the
//! top-level keys renamed (prefix, case), nested values as JSON text or,
//! with `flatten`, as keys of their own; keys dropped (with `dropNull` also
//! every `null`), then constants set.
//! A payload that is not an object stays.

use std::collections::HashSet;

use decyra_model::entrypoint::{EntrypointSpec, InputNames};
use serde_json::map::Entry;
use serde_json::{Map, Value};

pub struct Names {
    rename: Option<InputNames>,
    keep_json: HashSet<String>,
    drop: HashSet<String>,
    set: Map<String, Value>,
}

impl Names {
    /// `None` when the entrypoint neither renames nor sets.
    pub fn compile(spec: &EntrypointSpec) -> Option<Self> {
        if spec.names.is_none() && spec.set.is_empty() {
            return None;
        }
        let names = spec.names.clone();
        let list = |pick: fn(&InputNames) -> &Vec<String>| {
            (names.iter())
                .flat_map(|n| pick(n).iter().cloned())
                .collect()
        };
        Some(Self {
            keep_json: list(|n| &n.keep_json),
            drop: list(|n| &n.drop),
            rename: names,
            set: spec.set.clone(),
        })
    }

    /// Renames and sets in place; `Err` when two keys get the same name.
    pub fn apply(&self, payload: &mut Value) -> Result<(), String> {
        let Value::Object(fields) = payload else {
            return Ok(());
        };
        if let Some(names) = &self.rename {
            let mut renamed = Map::with_capacity(fields.len());
            for (raw, value) in std::mem::take(fields) {
                if !self.drop.is_empty() && self.drop.contains(&raw)
                    || names.drop_null && value.is_null() && !self.keep_json.contains(&raw)
                {
                    continue;
                }
                let name = names.rename(&raw);
                if names.flatten && value.is_object() && !self.keep_json.contains(&raw) {
                    flatten_into(&mut renamed, names, &raw, name, value)?;
                } else {
                    insert(&mut renamed, &raw, name, self.value(&raw, value))?;
                }
            }
            *fields = renamed;
        }
        for (key, value) in &self.set {
            fields.insert(key.clone(), value.clone());
        }
        Ok(())
    }

    /// A `keepJson` key's value as text; other objects and arrays as JSON
    /// text; scalars as they came.
    fn value(&self, raw: &str, value: Value) -> Value {
        match value {
            Value::Object(_) | Value::Array(_) => Value::String(value.to_string()),
            Value::Number(_) | Value::Bool(_)
                if !self.keep_json.is_empty() && self.keep_json.contains(raw) =>
            {
                Value::String(value.to_string())
            }
            scalar => scalar,
        }
    }
}

/// A nested object's leaves under `name`; arrays as JSON text.
fn flatten_into(
    out: &mut Map<String, Value>,
    names: &InputNames,
    raw: &str,
    name: String,
    value: Value,
) -> Result<(), String> {
    match value {
        Value::Object(children) => {
            for (key, child) in children {
                flatten_into(out, names, raw, names.child(&name, &key), child)?;
            }
            Ok(())
        }
        Value::Array(_) => insert(out, raw, name, Value::String(value.to_string())),
        Value::Null if names.drop_null => Ok(()),
        scalar => insert(out, raw, name, scalar),
    }
}

fn insert(
    out: &mut Map<String, Value>,
    raw: &str,
    name: String,
    value: Value,
) -> Result<(), String> {
    match out.entry(name) {
        Entry::Vacant(slot) => {
            slot.insert(value);
            Ok(())
        }
        Entry::Occupied(slot) => {
            let name = slot.key();
            Err(format!(
                "input '{raw}' and another key both become '{name}'"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::Names;

    fn names(spec: &Value) -> Names {
        let mut entrypoint = json!({"type": "http", "pipelineRef": "p"});
        entrypoint
            .as_object_mut()
            .unwrap()
            .extend(spec.as_object().unwrap().clone());
        Names::compile(&serde_json::from_value(entrypoint).unwrap()).unwrap()
    }

    #[test]
    fn keys_are_renamed_nested_values_become_text_and_constants_override() {
        let names = names(&json!({
            "names": {"prefix": "F_", "case": "upper", "keepJson": ["lang", "count"], "drop": ["url"]},
            "set": {"F_SOURCE": "21", "F_SIZE": 5}
        }));
        let mut payload = json!({
            "size": 12.5, "lang": "de", "count": 3, "url": "x", "ok": true,
            "ext": {"b": 1, "a": [2]}, "list": [1, "x"], "none": null
        });
        names.apply(&mut payload).unwrap();
        let expected = json!({
            "F_SIZE": 5, "F_LANG": "de", "F_COUNT": "3", "F_OK": true,
            "F_EXT": r#"{"b":1,"a":[2]}"#, "F_LIST": r#"[1,"x"]"#, "F_NONE": null,
            "F_SOURCE": "21"
        });
        assert_eq!(payload, expected);
        let keys: Vec<&String> = payload.as_object().unwrap().keys().collect();
        assert_eq!(
            keys[..3],
            ["F_SIZE", "F_LANG", "F_COUNT"],
            "order as received"
        );
    }

    #[test]
    fn flatten_gives_nested_objects_keys_of_their_own() {
        let names = names(&json!({
            "names": {"prefix": "F_", "case": "upper", "flatten": true, "keepJson": ["ext"]}
        }));
        let mut payload = json!({
            "order": {"itemId": "c1", "shortName": "o"}, "tenant": "t",
            "firstStep": {"name": "X", "data": {"nodeId": "d", "ids": [1, 2]}},
            "ext": {"a": 1}, "empty": {}
        });
        names.apply(&mut payload).unwrap();
        let expected = json!({
            "F_ORDER_ITEMID": "c1", "F_ORDER_SHORTNAME": "o", "F_TENANT": "t",
            "F_FIRSTSTEP_NAME": "X", "F_FIRSTSTEP_DATA_NODEID": "d",
            "F_FIRSTSTEP_DATA_IDS": "[1,2]", "F_EXT": r#"{"a":1}"#
        });
        assert_eq!(payload, expected, "an empty object leaves no key");
        let names = self::names(&json!({"names": {"case": "upper", "flatten": true}}));
        let mut payload = json!({"a": {"b": 1}, "A_B": 2});
        let error = names.apply(&mut payload).unwrap_err();
        assert!(error.contains("both become 'A_B'"), "{error}");
    }

    #[test]
    fn flatten_with_a_dot_names_with_dot_separator() {
        let names = self::names(&json!({"names": {"flatten": true, "separator": "."}}));
        let mut payload = json!({"user": {"displayName": "A", "id": {"n": 1}}, "action": "x"});
        names.apply(&mut payload).unwrap();
        assert_eq!(
            payload,
            json!({"user.displayName": "A", "user.id.n": 1, "action": "x"})
        );
    }

    #[test]
    fn two_keys_with_one_name_refuse_the_event() {
        let names = names(&json!({"names": {"case": "lower"}}));
        let mut payload = json!({"Id": 1, "ID": 2});
        let error = names.apply(&mut payload).unwrap_err();
        assert!(error.contains("both become 'id'"), "{error}");
    }

    #[test]
    fn set_alone_keeps_names_and_nested_values() {
        let names = names(&json!({"set": {"source": "feed"}}));
        let mut payload = json!({"a": {"b": 1}});
        names.apply(&mut payload).unwrap();
        assert_eq!(payload, json!({"a": {"b": 1}, "source": "feed"}));
        let mut other = json!([1]);
        names.apply(&mut other).unwrap();
        assert_eq!(other, json!([1]), "not an object: unchanged");
    }

    #[test]
    fn drop_null_removes_nulls_at_the_top_and_in_flattened_leaves() {
        let names = names(&json!({
            "names": {"flatten": true, "dropNull": true, "keepJson": ["raw"]}
        }));
        let mut payload = json!({
            "a": null, "b": "x", "order": {"id": null, "kind": "k"},
            "list": [1, null], "raw": null
        });
        names.apply(&mut payload).unwrap();
        let expected = json!({"b": "x", "order_kind": "k", "list": "[1,null]", "raw": null});
        assert_eq!(payload, expected);
    }
}
