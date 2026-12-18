//! Block `onnx`: contract, catalog and load-time compile. The value is a
//! record of the configured outputs (a number for an output of one element
//! or a picked element, else the flattened list; NaN and ±inf kept), plus
//! `variant`, `version`, `data` and `shadow` when the step uses them.

use std::collections::BTreeMap;
use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::variants::{self, Pick};
use decyra_sdk::{CompileCx, Config, Node, NodeType, OutputsCx, Variable, parse_config};
use serde_json::Value;

use crate::call::{Layout, OnnxNode};
use crate::config::OnnxConfig;
use crate::feed;
use crate::load::{self, Loaded};
use crate::model::Declared;
use crate::source::{self, Sources};

pub(crate) struct OnnxType;

impl NodeType for OnnxType {
    fn kind(&self) -> &'static str {
        "onnx"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<OnnxConfig>()
    }

    fn contract(&self) -> Contract {
        let text = || Param::new(ValueType::Text).optional();
        let record = Param::new(ValueType::Record);
        let params = [
            (
                "model",
                text().refers_to_table(),
                "Bundle file with the ONNX model",
            ),
            (
                "sha256",
                text(),
                "The SHA-256 the model or package file must have",
            ),
            (
                "package",
                text().refers_to_table(),
                "A model package (format onnx)",
            ),
            (
                "variants",
                record.clone().optional(),
                "Named models: {model, sha256} or {package}",
            ),
            (
                "packages",
                text(),
                "Variants found in the bundle, e.g. models/seq/*/package.json",
            ),
            (
                "variantBy",
                text(),
                "Pick variants by version or data.<path> of their package",
            ),
            (
                "version",
                text(),
                "Default model: the highest package version that fits",
            ),
            (
                "shadow",
                text(),
                "A variant evaluated alongside, reported as shadow",
            ),
            (
                "inputs",
                record.clone(),
                "Model inputs by name: {value, dtype, shape, fields, sequence, missing}",
            ),
            (
                "outputs",
                record.clone(),
                "Step values by name: a model output, or {output, index}",
            ),
            (
                "limits",
                record.optional(),
                "Bounds of one call: {maxElements}",
            ),
        ];
        let mut c = Contract::new("onnx", "1.0.0").input("variant", ValueType::Text);
        for (name, mut param, description) in params {
            param.description = Some(description.to_owned());
            c = c.param(name, param);
        }
        if let Some(port) = c.inputs.get_mut("variant") {
            port.optional = true;
        }
        c.description =
            Some("Runs an ONNX model (e.g. a GRU over recent events) on pipeline values".into());
        c.open_outputs = true;
        c
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let Ok(config) = parse_config::<OnnxConfig>(config) else {
            return Vec::new();
        };
        let mut out: Vec<Variable> = (config.outputs.iter())
            .map(|(name, output)| match output.parts() {
                (_, Some(_)) => Variable::new(name, "number"),
                _ => Variable::new(name, "any"),
            })
            .collect();
        if config.variant.is_some() {
            out.push(Variable::new("variant", "text"));
        }
        if packaged(&config) {
            out.push(Variable::new("version", "text"));
            out.push(Variable::new("data", "any"));
        }
        if config.shadow.is_some() {
            out.push(Variable::new("shadow.variant", "text"));
            out.push(Variable::new("shadow.version", "text"));
            out.push(Variable::new("shadow.error", "text"));
            for name in config.outputs.keys() {
                out.push(Variable::new(format!("shadow.{name}"), "any"));
            }
        }
        out
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: OnnxConfig = parse_config(config)?;
        let sources = source::resolve(cx, &c)?;
        let (direct, models) = load_all(cx, &c, &sources)?;
        if let Some(shadow) = c.shadow.as_deref().filter(|s| !models.contains_key(*s)) {
            return Err(format!("shadow '{shadow}' is not a variant"));
        }
        let keys = match &c.variant_by {
            Some(field) => {
                let keys = variants::keys(field, source::described(&sources.variants))?;
                Some((field.clone(), keys))
            }
            None => None,
        };
        let packaged = direct
            .iter()
            .chain(models.values())
            .any(|l| l.version.is_some());
        let layout = Layout::new(&c, packaged)?;
        let variant = (c.variant.as_ref().map(feed::reference))
            .transpose()?
            .map(|v| cx.template(&v))
            .transpose()?;
        let names: Vec<String> = c.inputs.keys().cloned().collect();
        let feeds = feed::compile(cx, c.inputs, &names)?;
        let len = feeds.iter().map(|f| f.len).sum::<usize>();
        let all = direct.iter().chain(models.values());
        within(all.map(|l| l.elements(len)).max(), c.limits.max_elements)?;
        Ok(Box::new(OnnxNode {
            feeds,
            direct,
            variants: models,
            pick: Pick::new(variant, keys),
            shadow: c.shadow,
            layout,
        }))
    }
}

/// The tensor elements of a call with the largest model, at most `max`.
fn within(elements: Option<usize>, max: usize) -> Result<(), String> {
    match elements {
        Some(elements) if elements > max => Err(format!(
            "{elements} tensor elements per call exceed limits.maxElements {max}"
        )),
        _ => Ok(()),
    }
}

type Models = (Option<Arc<Loaded>>, BTreeMap<String, Arc<Loaded>>);

/// Every model of the step loaded and checked against the declaration;
/// with `version` the default is the named model it picks.
fn load_all(cx: &CompileCx<'_>, c: &OnnxConfig, sources: &Sources) -> Result<Models, String> {
    let declared: Vec<Declared> = (c.inputs.iter())
        .map(|(name, input)| Declared {
            name,
            dtype: input.dtype,
            shape: &input.shape,
        })
        .collect();
    let load = |source| load::load(cx, source, &declared, &c.outputs);
    let mut models = BTreeMap::new();
    for (name, source) in &sources.variants {
        let loaded = load(source).map_err(|e| format!("variant '{name}': {e}"))?;
        models.insert(name.clone(), Arc::new(loaded));
    }
    let direct = match (&sources.direct, &sources.default) {
        (Some(source), _) => Some(Arc::new(load(source)?)),
        (None, Some(name)) => models.get(name).cloned(),
        (None, None) => None,
    };
    Ok((direct, models))
}

/// The step's models may come from packages (for the catalog, before load).
fn packaged(c: &OnnxConfig) -> bool {
    c.package.is_some()
        || c.packages.is_some()
        || c.version.is_some()
        || c.variants.values().any(|v| v.package.is_some())
}
