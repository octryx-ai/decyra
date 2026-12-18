//! Contracts of what exists already: a node type from the JSON Schema of
//! its configuration, and a `kind: Block` from its declared contract.

use serde_json::Value;

use super::{Contract, Needs, Param, Port, ValueType};
use crate::block::{BlockSpec, Field, FieldType, Setting, TenantProperty};

impl Contract {
    /// A node type's contract from its config schema: every field is a
    /// parameter that may be an expression (configs are templates), the
    /// outputs are open. Unknown fields are allowed unless the schema
    /// forbids them.
    pub fn from_config_schema(name: &str, version: &str, schema: &Value) -> Self {
        let mut contract = Self::new(name, version);
        let required: Vec<&str> = (schema.get("required").and_then(Value::as_array))
            .map_or_else(Vec::new, |r| r.iter().filter_map(Value::as_str).collect());
        let properties = schema.get("properties").and_then(Value::as_object);
        for (field, property) in properties.into_iter().flatten() {
            let (kind, nullable) = schema_type(property);
            let mut param = Param::new(kind).dynamic();
            param.default = property.get("default").cloned();
            param.optional = nullable || !required.contains(&field.as_str());
            param.description =
                (property.get("description").and_then(Value::as_str)).map(str::to_owned);
            contract.params.insert(field.clone(), param);
        }
        contract.other_params = schema.get("additionalProperties") != Some(&Value::Bool(false));
        contract.open_outputs = true;
        contract.description =
            (schema.get("description").and_then(Value::as_str)).map(str::to_owned);
        contract
    }

    /// A bundle block's contract: inputs, outputs and settings as declared;
    /// a setting is dynamic where it may come from a tenant property.
    pub fn of_block(name: &str, spec: &BlockSpec) -> Self {
        let mut contract = Self::new(name, &spec.version);
        contract.description.clone_from(&spec.title);
        contract.inputs = (spec.inputs.iter())
            .map(|(n, field)| (n.clone(), port(field)))
            .collect();
        contract.outputs = (spec.outputs.iter())
            .map(|(n, field)| (n.clone(), port(field)))
            .collect();
        contract.params = (spec.settings.iter())
            .map(|(n, setting)| (n.clone(), param(setting)))
            .collect();
        contract.needs = Needs {
            sources: spec.needs.clone(),
            tables: Vec::new(),
        };
        contract
    }
}

fn port(field: &Field) -> Port {
    Port {
        kind: field_type(field.kind),
        optional: field.optional,
        description: field.description.clone(),
    }
}

fn param(setting: &Setting) -> Param {
    Param {
        kind: field_type(setting.kind),
        default: setting.default.clone(),
        optional: false,
        dynamic: setting.tenant_property == TenantProperty::Allowed,
        refers: None,
        description: setting.description.clone(),
    }
}

/// The value type of a block field type.
pub fn field_type(kind: FieldType) -> ValueType {
    match kind {
        FieldType::Number | FieldType::Integer => ValueType::Number,
        FieldType::Text => ValueType::Text,
        FieldType::Boolean => ValueType::Bool,
        FieldType::List => ValueType::List,
        FieldType::Map => ValueType::Record,
        FieldType::Any => ValueType::Any,
    }
}

/// The value type a JSON Schema describes, and whether it admits `null`;
/// references and combinations are `any`.
fn schema_type(schema: &Value) -> (ValueType, bool) {
    let names: Vec<&str> = match schema.get("type") {
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => return (ValueType::Any, false),
    };
    let nullable = names.contains(&"null");
    let kinds: Vec<ValueType> = (names.iter())
        .filter(|n| **n != "null")
        .map(|name| match *name {
            "string" => ValueType::Text,
            "number" | "integer" => ValueType::Number,
            "boolean" => ValueType::Bool,
            "array" => ValueType::List,
            "object" => ValueType::Record,
            _ => ValueType::Any,
        })
        .collect();
    match kinds.as_slice() {
        [single] => (*single, nullable),
        _ => (ValueType::Any, nullable),
    }
}
