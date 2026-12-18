//! Block settings from a tenant property, with its state:
//! `settings: {review_from: {tenantProperty: review_from}}` reads the
//! property from the `resolve_tenant` node `tenant` (or `from: <node>`).
//! A property that is set gives its value; one that is explicitly empty
//! gives `null` and no default applies; one that is absent leaves the
//! setting to its default. A plain template cannot tell empty from absent.

use decyra_model::block::TenantProperty;
use decyra_sdk::{CompileCx, Eval, Template};
use serde_json::{Map, Value, json};

use crate::block::CompiledBlock;

pub(crate) struct FromTenant {
    setting: String,
    property: String,
    tenant: Template,
}

impl FromTenant {
    pub fn setting(&self) -> &str {
        &self.setting
    }
}

/// Takes the tenant references out of `given`; each must name a setting
/// that allows a tenant property.
pub(crate) fn split(
    block: &CompiledBlock,
    given: &mut Map<String, Value>,
    module_cx: &mut CompileCx,
) -> Result<Vec<FromTenant>, String> {
    let names: Vec<String> = (given.iter())
        .filter(|(_, v)| v.get("tenantProperty").is_some())
        .map(|(k, _)| k.clone())
        .collect();
    let mut refs = Vec::with_capacity(names.len());
    for name in names {
        let value = given.remove(&name).unwrap_or_default();
        let allowed = block.settings.get(&name).map(|s| s.tenant_property);
        if allowed != Some(TenantProperty::Allowed) {
            return Err(format!(
                "{}: setting '{name}' cannot come from a tenant property",
                block.key
            ));
        }
        let property = value["tenantProperty"]
            .as_str()
            .ok_or("tenantProperty must be a name")?;
        let from = value
            .get("from")
            .map_or(Some("tenant"), Value::as_str)
            .ok_or("from must be a node id")?;
        if value
            .as_object()
            .is_some_and(|o| o.keys().any(|k| k != "tenantProperty" && k != "from"))
        {
            return Err(format!(
                "{}: setting '{name}' takes tenantProperty and from only",
                block.key
            ));
        }
        let tenant = module_cx.template(&json!(format!("${{nodes.{from}}}")))?;
        refs.push(FromTenant {
            setting: name,
            property: property.to_owned(),
            tenant,
        });
    }
    Ok(refs)
}

/// Fills `settings` from the tenant: set → value, empty → `null`, absent
/// → the block's default (or an error when it has none).
pub(crate) fn apply(
    refs: &[FromTenant],
    block: &CompiledBlock,
    ev: &mut Eval<'_>,
    settings: &mut Value,
) -> Result<(), String> {
    for r in refs {
        let tenant = ev.template(&r.tenant)?;
        let value = match tenant["states"][&r.property].as_str() {
            Some("set") => tenant["values"][&r.property].clone(),
            Some("empty") => Value::Null,
            _ if block.defaults.contains_key(&r.setting) => continue,
            _ => {
                let (key, property) = (&block.key, &r.property);
                return Err(format!(
                    "{key}: tenant property '{property}' is not set and the setting has no default"
                ));
            }
        };
        if let Some(map) = settings.as_object_mut() {
            map.insert(r.setting.clone(), value);
        }
    }
    Ok(())
}
