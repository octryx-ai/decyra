//! The field table of a state: `{"fields": [{"name", "type", "default"}]}`,
//! compiled once into the fields' slots and their defaults as script values.

use std::sync::Arc;

use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::table::Fields;

/// The type of a field: what its default becomes in scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    /// A float (`0.0` without a default); a JSON integer becomes a float.
    Number,
    /// A whole number (`0`).
    Integer,
    /// Text (`""`).
    Text,
    /// `true` / `false` (`false`).
    Bool,
    /// A changeable array (`[]`).
    List,
    /// A changeable map (`#{}`).
    Record,
    /// Any JSON value as it is (`()` without a default).
    Any,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    fields: Vec<Field>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    name: String,
    #[serde(rename = "type")]
    kind: FieldKind,
    #[serde(default)]
    default: Option<Value>,
}

/// Fields with their defaults, shared by every state of a revision.
#[derive(Clone)]
pub struct Schema(Arc<Inner>);

struct Inner {
    fields: Arc<Fields>,
    /// Per slot of `fields`.
    defaults: Vec<Dynamic>,
}

impl Schema {
    /// Reads a field table; every problem names the field.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let table: Table =
            serde_json::from_value(value.clone()).map_err(|e| format!("field table: {e}"))?;
        let fields = Fields::new(table.fields.iter().map(|f| f.name.as_str()));
        if fields.len() != table.fields.len() {
            return Err("field table: a name occurs twice".into());
        }
        let mut defaults = vec![Dynamic::UNIT; fields.len()];
        for field in &table.fields {
            let value = default(field.kind, field.default.as_ref())
                .map_err(|e| format!("field '{}': {e}", field.name))?;
            if let Some(slot) = fields.slot(&field.name) {
                defaults[slot] = value;
            }
        }
        Ok(Self(Arc::new(Inner { fields, defaults })))
    }

    pub fn fields(&self) -> &Arc<Fields> {
        &self.0.fields
    }

    pub fn default_at(&self, slot: usize) -> &Dynamic {
        &self.0.defaults[slot]
    }
}

/// The default of a field as a script value, checked against its type.
fn default(kind: FieldKind, value: Option<&Value>) -> Result<Dynamic, String> {
    let Some(value) = value else {
        return Ok(zero(kind));
    };
    let wrong = || format!("default {value} is no {kind:?}").to_lowercase();
    Ok(match (kind, value) {
        (FieldKind::Number, Value::Number(n)) => Dynamic::from_float(n.as_f64().ok_or_else(wrong)?),
        (FieldKind::Integer, Value::Number(n)) => Dynamic::from_int(n.as_i64().ok_or_else(wrong)?),
        (FieldKind::Text, Value::String(s)) => Dynamic::from(s.clone()),
        (FieldKind::Bool, Value::Bool(b)) => Dynamic::from_bool(*b),
        (FieldKind::List, Value::Array(_))
        | (FieldKind::Record, Value::Object(_))
        | (FieldKind::Any, _) => crate::convert::dynamic(value)?,
        _ => return Err(wrong()),
    })
}

fn zero(kind: FieldKind) -> Dynamic {
    match kind {
        FieldKind::Number => Dynamic::from_float(0.0),
        FieldKind::Integer => Dynamic::from_int(0),
        FieldKind::Text => Dynamic::from(""),
        FieldKind::Bool => Dynamic::FALSE,
        FieldKind::List => Dynamic::from_array(rhai::Array::new()),
        FieldKind::Record => Dynamic::from_map(rhai::Map::new()),
        FieldKind::Any => Dynamic::UNIT,
    }
}
