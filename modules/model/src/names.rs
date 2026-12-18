//! `featureNames` of `xgboost`: the input names in model order, as a list or
//! as a table reference `<file>#/<pointer>` to a list of texts in a bundle
//! data file (JSON or YAML), e.g. the input order a generator writes next to
//! the model (`tables/model.json#/inputs`), so the names are not copied into
//! the package or the step.

use decyra_sdk::CompileCx;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum Names {
    List(Vec<String>),
    /// `<file>#/<pointer>`: a list of texts in a bundle data file.
    Reference(String),
}

impl Names {
    pub(crate) fn resolve(self, cx: &CompileCx<'_>) -> Result<Vec<String>, String> {
        let reference = match self {
            Self::List(names) => return Ok(names),
            Self::Reference(reference) => reference,
        };
        let (file, pointer) = reference
            .split_once('#')
            .ok_or_else(|| format!("featureNames '{reference}': expected <file>#/<pointer>"))?;
        let bytes = cx.file_bytes(file)?;
        let document: Value = if decyra_sdk::data_file::is_yaml(file) {
            let text = std::str::from_utf8(bytes).map_err(|e| format!("'{file}': {e}"))?;
            decyra_sdk::data_file::parse(file, text).map_err(|e| format!("'{file}': {e}"))?
        } else {
            serde_json::from_slice(bytes).map_err(|e| format!("'{file}': invalid JSON: {e}"))?
        };
        let found = document
            .pointer(pointer)
            .ok_or_else(|| format!("featureNames: '{file}' has nothing at '{pointer}'"))?;
        let names: Option<Vec<String>> = (found.as_array()).and_then(|items| {
            (items.iter())
                .map(|v| v.as_str().map(str::to_owned))
                .collect()
        });
        names.ok_or_else(|| format!("featureNames: '{reference}' is not a list of texts"))
    }
}
