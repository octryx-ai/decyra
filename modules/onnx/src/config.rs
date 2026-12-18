//! The step configuration of `onnx`: the model file, how each model input
//! is filled from pipeline values (tensor type and shape declared, checked
//! against the model at load), which outputs become the step's value, and
//! the bounds of one call.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct OnnxConfig {
    /// Bundle file with the ONNX model; a large file may be a pointer into
    /// the artifact store like any other bundle file.
    pub model: Option<String>,
    /// The SHA-256 the `model` (or `package`) file must have.
    pub sha256: Option<String>,
    /// A model package instead of `model`: `{format: onnx, version, model,
    /// sha256, opset, inputs, outputs, data}`, as the model import writes it.
    pub package: Option<String>,
    /// Named models; the input `variant` picks one per event.
    #[serde(default)]
    pub variants: BTreeMap<String, SourceConfig>,
    /// Variants found in the bundle: a glob such as
    /// `models/seq/*/package.json`, each package named after its folder.
    pub packages: Option<String>,
    /// Pick variants by a package field instead of their name: `version`
    /// or a path below `data` (unique per variant).
    pub variant_by: Option<String>,
    /// The model when the event picks no variant: the package with the
    /// highest version that fits (`1.2.0` exactly, `1.2` or `1` as a range).
    pub version: Option<String>,
    /// Which variant (a value reference): its name, or with `variantBy`
    /// the field's value; `null` means the model given directly.
    pub variant: Option<Value>,
    /// A variant evaluated alongside; reported as `shadow`, never decides.
    pub shadow: Option<String>,
    /// Model inputs by their name in the model.
    pub inputs: BTreeMap<String, InputConfig>,
    /// The step's values by name: a model output (its name), or
    /// `{output, index}` for one element of it.
    pub outputs: BTreeMap<String, OutputConfig>,
    /// Limits per call: `maxElements`, the elements of all input and output tensors together.
    #[serde(default)]
    pub limits: Limits,
}

/// One named model: a file (with an optional SHA-256) or a package.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceConfig {
    pub model: Option<String>,
    pub package: Option<String>,
    pub sha256: Option<String>,
}

/// One model input: where its numbers come from and its tensor form.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct InputConfig {
    /// A value reference (`history.recent`), an expression (`"${…}"`) or a
    /// literal. Left out for an input a sequence fills (`mask`, `count`).
    pub value: Option<Value>,
    pub dtype: DType,
    /// The tensor shape; every dimension fixed (e.g. batch 1).
    pub shape: Vec<usize>,
    /// Names read from a record (or from each item's payload of a
    /// sequence) in this order; `@t` is a `recent` item's time.
    pub fields: Option<Vec<String>>,
    /// The value is a list of items, padded or truncated to a length.
    pub sequence: Option<SequenceConfig>,
    /// The number for a missing value (`null`, a missing field); NaN if not set.
    pub missing: Option<f64>,
}

/// A list as a fixed-length sequence, oldest item first.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct SequenceConfig {
    /// Items the model sees; the newest are kept.
    pub length: usize,
    /// `recent`: a profile's `[[t, id, payload], …]`, newest first
    /// (default); `newestFirst` / `oldestFirst`: the items are payloads.
    #[serde(default)]
    pub items: Items,
    /// Where the padding goes: `start` (default, the newest item is last)
    /// or `end`.
    #[serde(default)]
    pub pad: Pad,
    /// The number in padded positions.
    #[serde(default)]
    pub pad_value: f64,
    /// A model input that gets the mask: 1 for an item, 0 for padding.
    pub mask: Option<String>,
    /// A model input that gets the number of items (at most `length`).
    pub count: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Items {
    #[default]
    Recent,
    NewestFirst,
    OldestFirst,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Pad {
    #[default]
    Start,
    End,
}

/// Tensor element types the block can fill.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DType {
    Float32,
    Float64,
    Int32,
    Int64,
    Bool,
}

impl DType {
    /// The name in the step and in a package's signature.
    pub fn name(self) -> &'static str {
        match self {
            Self::Float32 => "float32",
            Self::Float64 => "float64",
            Self::Int32 => "int32",
            Self::Int64 => "int64",
            Self::Bool => "bool",
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum OutputConfig {
    Name(String),
    Pick(PickConfig),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PickConfig {
    /// The model output.
    pub output: String,
    /// One element of the flattened output (e.g. 1 for the second class).
    pub index: Option<usize>,
}

/// Bounds of one call, checked when the bundle loads.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Limits {
    /// Elements of all input and output tensors together.
    #[serde(default = "max_elements")]
    pub max_elements: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_elements: max_elements(),
        }
    }
}

fn max_elements() -> usize {
    1 << 20
}

impl OutputConfig {
    pub fn parts(&self) -> (&str, Option<usize>) {
        match self {
            Self::Name(name) => (name, None),
            Self::Pick(pick) => (&pick.output, pick.index),
        }
    }
}
