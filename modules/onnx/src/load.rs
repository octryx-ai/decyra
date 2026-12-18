//! One model of the step ready to call. Checks in this order, so an error
//! names what the author can fix: the file's SHA-256 (pinned, or the one
//! its package names); a package's signature against the step's
//! declaration; the declaration against the model itself (tract); the
//! package's signature against the model's protobuf. Then the shared plan,
//! where each model input sits among the declared ones (variants may order
//! their inputs differently) and the outputs the step picks.

use std::collections::BTreeMap;
use std::sync::Arc;

use decyra_sdk::CompileCx;
use rhai::Dynamic;

use crate::config::OutputConfig;
use crate::model::{self, Declared, Model};
use crate::signature;
use crate::source::{self, Source};

pub(crate) struct Loaded {
    pub model: Arc<Model>,
    /// For each model input, the index of its feed (declared order).
    pub order: Vec<usize>,
    /// One per step output, in the order of `outputs`.
    pub picks: Vec<Pick>,
    /// A package's `version` and `data` (when it has any).
    pub version: Option<Dynamic>,
    pub data: Option<Dynamic>,
}

/// A step value: a model output, whole or one element of it.
pub(crate) struct Pick {
    pub output: usize,
    pub index: Option<usize>,
    /// The output has exactly one element.
    pub single: bool,
}

pub(crate) fn load(
    cx: &CompileCx<'_>,
    source: &Source,
    declared: &[Declared],
    outputs: &BTreeMap<String, OutputConfig>,
) -> Result<Loaded, String> {
    let bytes = cx.file_bytes(&source.file)?;
    let sha = source::pinned(&source.file, bytes, source.sha256.as_deref())?;
    let names: Vec<&str> = outputs.values().map(|o| o.parts().0).collect();
    if let Some(package) = &source.package {
        signature::check(&package.signature, declared, &names)?;
    }
    let model = model::shared(bytes, &sha, declared)?;
    let (mut version, mut data) = (None, None);
    if let Some(package) = &source.package {
        if let Some(why) = signature::mismatch(&package.signature, &model.signature) {
            return Err(format!("the package's signature: {why}"));
        }
        version = Some(Dynamic::from(package.version.clone()));
        if !package.data.is_null() {
            let value = decyra_sdk::scripts::dynamic(&package.data)?;
            data = Some(decyra_sdk::scripts::shared(value));
        }
    }
    let order = (model.inputs.iter())
        .map(|name| declared.iter().position(|d| d.name == name))
        .collect::<Option<Vec<_>>>()
        .ok_or("a model input is not declared")?;
    Ok(Loaded {
        picks: picks(outputs, &model)?,
        model,
        order,
        version,
        data,
    })
}

fn picks(outputs: &BTreeMap<String, OutputConfig>, model: &Model) -> Result<Vec<Pick>, String> {
    if outputs.is_empty() {
        return Err("outputs: name at least one model output".into());
    }
    let names: Vec<&str> = model.outputs.iter().map(|o| o.name.as_str()).collect();
    (outputs.iter())
        .map(|(key, output)| {
            let (name, index) = output.parts();
            let at = (names.iter().position(|n| *n == name)).ok_or_else(|| {
                format!("outputs.{key}: the model has no output '{name}'; it has {names:?}")
            })?;
            let len: usize = model.outputs[at].shape.iter().product();
            if let Some(i) = index.filter(|&i| i >= len) {
                return Err(format!("outputs.{key}: index {i} of {len} elements"));
            }
            Ok(Pick {
                output: at,
                index,
                single: len == 1,
            })
        })
        .collect()
}

impl Loaded {
    /// Tensor elements of one call: the inputs plus this model's outputs.
    pub fn elements(&self, inputs: usize) -> usize {
        inputs
            + (self.model.outputs.iter())
                .map(|o| o.shape.iter().product::<usize>())
                .sum::<usize>()
    }
}
