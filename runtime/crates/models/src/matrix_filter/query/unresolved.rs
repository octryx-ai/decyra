//! What a model file read as written cannot hold: includes and catalogue `use`.

use serde_json::Value;

/// Why the model cannot be read as written: an `include` (expanded when
/// the solution compiles) or a catalogue `use` (resolved from the bundle
/// when it loads); `decyra model-form` reads one file as it is.
pub(super) fn unresolved(model: &Value) -> Option<&'static str> {
    if model.get("types").and_then(|t| t.get("use")).is_some() {
        return Some(
            "matrix_filter: types `use` names type catalogues of the bundle, read when it loads; \
             this reads one file (copy the catalogue's types into it to see the form)",
        );
    }
    has_include(model).then_some(
        "matrix_filter: `include` is expanded when the solution compiles; this reads the file as written \
         (run `decyra model-form` on the compiled model or on a copy with the includes expanded)",
    )
}

/// Whether a mapping in `value` has an `include` key.
fn has_include(value: &Value) -> bool {
    match value {
        Value::Object(o) => o.contains_key("include") || o.values().any(has_include),
        Value::Array(a) => a.iter().any(has_include),
        _ => false,
    }
}
