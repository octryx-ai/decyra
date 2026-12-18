//! Shared declarations for compiled variable slots.
use serde::{Deserialize, Serialize};
use serde_json::Value;
mod declared;
#[cfg(feature = "legacy-rhai")]
mod matrix_spec;
mod native;
pub use declared::{Declared, types};
#[cfg(feature = "legacy-rhai")]
mod legacy;
#[cfg(feature = "legacy-rhai")]
pub use legacy::*;

/// One declared type: as a matrix column (`int`, `float`, `text`, `bool`,
/// `category` with `min`, `max`, `round`, `categories`, `default`), or a
/// `matrix` with its column table in `spec`.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeDef {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    round: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    categories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<Value>,
    /// The column table of a `matrix` variable (`columns`, `maxRows`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spec: Option<Value>,
    /// A group: the names that all have this type (the key is a label);
    /// with `for`/`in` templates over rows, as `each` writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<String>,
    /// The row variable of the name templates (`{x}`, `{x.key}`).
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    each: Option<String>,
    /// The rows: a list, or a mapping (rows `{key, value}`).
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    rows: Option<Value>,
}

impl TypeDef {
    /// `text` or `bool` without any other setting: such a type stores
    /// nothing but its kind.
    pub fn plain_kind(&self) -> Option<&str> {
        let plain = self.min.is_none()
            && self.max.is_none()
            && self.round.is_none()
            && self.categories.is_empty()
            && self.default.is_none()
            && self.spec.is_none();
        (plain && matches!(self.kind.as_str(), "text" | "bool")).then_some(self.kind.as_str())
    }

    /// A plain type without settings (`int`, `float`, `text`, `bool`).
    fn plain(kind: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            min: None,
            max: None,
            round: None,
            categories: Vec::new(),
            default: None,
            spec: None,
            names: Vec::new(),
            each: None,
            rows: None,
        }
    }
}

impl TypeDef {
    /// A `matrix` declaration without `columns`: only its behaviour.
    pub(crate) fn behaviour_only(&self) -> bool {
        self.kind == "matrix"
            && self
                .spec
                .as_ref()
                .is_none_or(|s| s.get("columns").is_none())
    }

    /// This behaviour with the columns (and, unless it says one, the
    /// `maxRows`) of the block's matrix type `derived`.
    pub(crate) fn with_columns(&self, derived: &Value) -> Option<Self> {
        let theirs = derived.get("spec")?;
        let mut spec = self.spec.clone().unwrap_or_else(|| serde_json::json!({}));
        spec["columns"] = theirs.get("columns")?.clone();
        if spec.get("maxRows").is_none()
            && let Some(most) = theirs.get("maxRows")
        {
            spec["maxRows"] = most.clone();
        }
        let mut out = self.clone();
        out.spec = Some(spec);
        Some(out)
    }
}
/// The types of `derived` (name → a declared type's JSON) for the names
/// `declared` does not have.
pub(crate) fn derived(
    derived: &std::collections::BTreeMap<String, serde_json::Value>,
    declared: &mut std::collections::BTreeMap<String, crate::typed::TypeDef>,
) -> Result<std::collections::BTreeMap<String, crate::typed::TypeDef>, String> {
    // A declaration of only the matrix behaviour takes the block's columns.
    for (name, own) in declared.iter_mut().filter(|(_, t)| t.behaviour_only()) {
        if let Some(full) = derived.get(name).and_then(|d| own.with_columns(d)) {
            *own = full;
        }
    }
    let open: serde_json::Map<String, serde_json::Value> = (derived.iter())
        .filter(|(name, _)| !declared.contains_key(*name))
        .map(|(name, ty)| (name.clone(), ty.clone()))
        .collect();
    crate::typed::types(serde_json::Value::Object(open))
        .map_err(|e| format!("a block result's type: {e}"))
}
