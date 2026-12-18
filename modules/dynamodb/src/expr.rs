//! Builds condition and update expressions with placeholder names and
//! values, so no configured or caller text is ever spliced in.

use std::collections::HashMap;

use aws_sdk_dynamodb::types::AttributeValue;
use serde_json::Value;

use decyra_sdk::{Condition, Path, StateError, Step};

use crate::codec::Layout;

#[derive(Default)]
pub(crate) struct Expr {
    names: HashMap<String, String>,
    values: HashMap<String, AttributeValue>,
}

pub(crate) type Placeholders = (
    Option<HashMap<String, String>>,
    Option<HashMap<String, AttributeValue>>,
);

impl Expr {
    pub fn name(&mut self, raw: &str) -> String {
        if let Some((placeholder, _)) = self.names.iter().find(|(_, existing)| *existing == raw) {
            return placeholder.clone();
        }
        let placeholder = format!("#n{}", self.names.len());
        self.names.insert(placeholder.clone(), raw.to_owned());
        placeholder
    }

    pub fn value(&mut self, value: AttributeValue) -> String {
        let placeholder = format!(":v{}", self.values.len());
        self.values.insert(placeholder.clone(), value);
        placeholder
    }

    fn path(&mut self, path: &Path) -> String {
        path.segments()
            .iter()
            .map(|s| self.name(s))
            .collect::<Vec<_>>()
            .join(".")
    }

    pub fn condition(
        &mut self,
        condition: Condition,
        layout: &Layout,
    ) -> Result<String, StateError> {
        let partition = layout.partition_name();
        Ok(match condition {
            Condition::Exists => format!("attribute_exists({})", self.name(partition)),
            Condition::NotExists => {
                // An expired item reads as missing until DynamoDB deletes it,
                // so it must also count as absent here.
                let absent = format!("attribute_not_exists({})", self.name(partition));
                match layout.expiry() {
                    Some(field) => {
                        let field = self.name(field);
                        let now = self.value(AttributeValue::N(now_seconds().to_string()));
                        format!("({absent} OR {field} <= {now})")
                    }
                    None => absent,
                }
            }
            Condition::VersionIs(version) => {
                let field = layout.version.as_deref().ok_or_else(|| {
                    StateError::Invalid("versionIs needs a versionField on the datasource".into())
                })?;
                let field = self.name(field);
                if version == 0 {
                    let key = self.name(partition);
                    format!("attribute_exists({key}) AND attribute_not_exists({field})")
                } else {
                    let expected = self.value(AttributeValue::N(version.to_string()));
                    format!("{field} = {expected}")
                }
            }
        })
    }

    /// `SET … REMOVE …`; also bumps the version attribute when configured.
    pub fn update(&mut self, steps: &[Step], layout: &Layout) -> Result<String, StateError> {
        let mut sets = Vec::new();
        let mut removes = Vec::new();
        for step in steps {
            match step {
                Step::Set(path, value) => {
                    let target = self.path(path);
                    let value = self.value(attribute(value)?);
                    sets.push(format!("{target} = {value}"));
                }
                Step::Increment(path, by) => {
                    let target = self.path(path);
                    sets.push(self.add(&target, by, &Value::from(0))?);
                }
                Step::IncrementFrom(path, by, start) => {
                    let target = self.path(path);
                    sets.push(self.add(&target, by, start)?);
                }
                Step::Remove(path) => removes.push(self.path(path)),
            }
        }
        if let Some(field) = layout.version.as_deref() {
            let target = self.name(field);
            sets.push(self.add(&target, &Value::from(1), &Value::from(0))?);
        }
        let mut clauses = Vec::new();
        if !sets.is_empty() {
            clauses.push(format!("SET {}", sets.join(", ")));
        }
        if !removes.is_empty() {
            clauses.push(format!("REMOVE {}", removes.join(", ")));
        }
        Ok(clauses.join(" "))
    }

    /// `SET` of the whole stored document, bumping the version; the
    /// item's other attributes (expiry, update time) stay.
    pub fn document(
        &mut self,
        attribute: &str,
        stored: AttributeValue,
        layout: &Layout,
    ) -> Result<String, StateError> {
        let target = self.name(attribute);
        let value = self.value(stored);
        let mut sets = vec![format!("{target} = {value}")];
        if let Some(field) = layout.version.as_deref() {
            let target = self.name(field);
            sets.push(self.add(&target, &Value::from(1), &Value::from(0))?);
        }
        Ok(format!("SET {}", sets.join(", ")))
    }

    /// The item exists and has not expired.
    pub fn live(&mut self, layout: &Layout) -> String {
        let exists = format!("attribute_exists({})", self.name(layout.partition_name()));
        match layout.expiry() {
            Some(field) => {
                let field = self.name(field);
                let now = self.value(AttributeValue::N(now_seconds().to_string()));
                format!("{exists} AND (attribute_not_exists({field}) OR {field} > {now})")
            }
            None => exists,
        }
    }

    fn add(&mut self, target: &str, by: &Value, start: &Value) -> Result<String, StateError> {
        if !by.is_number() || !start.is_number() {
            return Err(StateError::Invalid("increment needs numbers".into()));
        }
        let start = self.value(AttributeValue::N(start.to_string()));
        let by = self.value(AttributeValue::N(by.to_string()));
        Ok(format!(
            "{target} = if_not_exists({target}, {start}) + {by}"
        ))
    }

    pub fn into_parts(self) -> Placeholders {
        let names = (!self.names.is_empty()).then_some(self.names);
        let values = (!self.values.is_empty()).then_some(self.values);
        (names, values)
    }
}

pub(crate) fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn attribute(value: &Value) -> Result<AttributeValue, StateError> {
    serde_dynamo::to_attribute_value(value).map_err(|e| StateError::Invalid(e.to_string()))
}
