//! What the profile nodes share: the store, the schema file and the key
//! pattern. In the key, `{profile}` and `{entity}` are replaced per profile;
//! `${…}` parts are evaluated once per execution, e.g.
//! `{pk: "{profile}#{entity}", tenant: "${meta.tenant}"}`.

use std::sync::Arc;

use decyra_sdk::{CompileCx, StateStore, Template};
use serde_json::Value;

use crate::schema::Schema;

pub struct Target {
    pub store: Arc<dyn StateStore>,
    pub schema: Arc<Schema>,
    pub key: Template,
}

impl Target {
    pub fn compile(
        cx: &mut CompileCx<'_>,
        datasource: &str,
        schema: &str,
        key: &Value,
    ) -> Result<Self, String> {
        let store =
            cx.connection(datasource)?.state.clone().ok_or_else(|| {
                format!("Datasource '{datasource}' does not offer state operations")
            })?;
        Ok(Self {
            store,
            schema: Arc::new(Schema::of_file(schema, cx.file(schema)?)?),
            key: cx.template(key)?,
        })
    }
}

/// The store key of one profile from the evaluated pattern.
pub fn store_key(pattern: &Value, profile: &str, entity: &str) -> Value {
    match pattern {
        Value::String(text) => Value::String(
            text.replace("{profile}", profile)
                .replace("{entity}", entity),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), store_key(v, profile, entity)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `{profile, entity}` of a key or change.
pub fn identity(value: &Value) -> Result<(&str, &str), String> {
    let text = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("'{name}' must be a string in {value}"))
    };
    Ok((text("profile")?, text("entity")?))
}
