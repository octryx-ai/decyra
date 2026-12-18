//! A field's type for the input contract: looked up, configured by the
//! field's `options`, its `as` checked.

use std::sync::Arc;

use decyra_model::entrypoint::InputField;
use decyra_sdk::{FieldType, Registry};

/// A field's type with its `options`; a removed type names its replacement.
pub(super) fn field_type(
    registry: &Registry,
    name: &str,
    field: &InputField,
) -> Result<Arc<dyn FieldType>, String> {
    let Some(kind) = registry.field(&field.kind) else {
        let digits = "type: digits` with `options: {strip: \" -\", length: [13, 19], checksum: mod10, mask: {keepStart: 6, keepEnd: 4}}";
        return Err(match field.kind.as_str() {
            "card_number" => {
                format!("input '{name}': type `card_number` is removed; use `{digits}`")
            }
            other => format!("input '{name}': no module provides type '{other}'"),
        });
    };
    match &field.options {
        Some(options) => kind
            .configured(options)
            .map_err(|e| format!("input '{name}': {e}")),
        None => Ok(Arc::clone(kind)),
    }
}

/// A field's `as` names a form of its type and goes with normalizing.
pub(super) fn check_form(
    name: &str,
    kind: &dyn FieldType,
    field: &InputField,
) -> Result<(), String> {
    let Some(form) = &field.form else {
        return Ok(());
    };
    if !kind.forms().contains(&form.as_str()) {
        let forms = kind.forms().join(", ");
        return Err(format!(
            "input '{name}': type '{}' has no form '{form}' (forms: {forms})",
            kind.kind()
        ));
    }
    if !field.normalize {
        return Err(format!("input '{name}': 'as' needs normalize"));
    }
    Ok(())
}
