//! Where the step's models come from: a bundle file (`model`, pinned by
//! `sha256`), a model package (`package`), named `variants` of either, and
//! the packages a glob finds (`packages`); `version` makes the package with
//! the highest fitting version the model of an event that picks no variant.
//! Finding, naming and picking are shared with `xgboost`
//! (`decyra_sdk::variants`). A package is one released model version as one
//! artifact, as the the producer model import writes it:
//! `{format: "onnx", version, model, sha256, opset, inputs, outputs, data}`
//! — the model file relative to the package, its SHA-256, the signature
//! (`signature.rs`) and values that belong to the model (e.g. cuts).

use std::collections::BTreeMap;

use decyra_sdk::variants::{self, Described};
use decyra_sdk::{CompileCx, sha256_hex};
use serde::Deserialize;
use serde_json::Value;

use crate::config::OnnxConfig;
use crate::signature::{Port, Signature};

/// One model of the step.
pub(crate) struct Source {
    /// Bundle file with the model.
    pub file: String,
    pub sha256: Option<String>,
    pub package: Option<Package>,
}

pub(crate) struct Package {
    pub version: String,
    pub data: Value,
    pub signature: Signature,
}

/// The models of a step: given directly, by name, and which named one is
/// the default (`version`).
pub(crate) struct Sources {
    pub direct: Option<Source>,
    pub variants: BTreeMap<String, Source>,
    pub default: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    model: String,
    sha256: String,
    opset: Option<i64>,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
    #[serde(default)]
    data: Value,
}

pub(crate) fn resolve(cx: &CompileCx<'_>, c: &OnnxConfig) -> Result<Sources, String> {
    let direct = one(
        cx,
        c.model.as_deref(),
        c.package.as_deref(),
        c.sha256.as_deref(),
    )?;
    let named = named(cx, c)?;
    let default = match &c.version {
        Some(_) if direct.is_some() => return Err("give model, package or version, not two".into()),
        Some(want) => Some(variants::newest(want, described(&named))?),
        None => None,
    };
    if direct.is_none() && default.is_none() && (named.is_empty() || c.variant.is_none()) {
        return Err("give model, package or version, or variants with variant".into());
    }
    Ok(Sources {
        direct,
        variants: named,
        default,
    })
}

/// The listed variants plus the packages `packages` finds; names are unique.
fn named(cx: &CompileCx<'_>, c: &OnnxConfig) -> Result<BTreeMap<String, Source>, String> {
    let mut named = BTreeMap::new();
    for (name, v) in &c.variants {
        let (model, package) = (v.model.as_deref(), v.package.as_deref());
        let source = one(cx, model, package, v.sha256.as_deref())
            .and_then(|s| s.ok_or_else(|| "give model or package".to_owned()))
            .map_err(|e| format!("variant '{name}': {e}"))?;
        named.insert(name.clone(), source);
    }
    let Some(pattern) = &c.packages else {
        return Ok(named);
    };
    for (name, path) in variants::found(&cx.file_paths(), pattern)? {
        let source = package(cx, &path, None).map_err(|e| format!("variant '{name}': {e}"))?;
        if named.insert(name.clone(), source).is_some() {
            return Err(format!(
                "packages '{pattern}': variant '{name}' is also listed"
            ));
        }
    }
    Ok(named)
}

/// The named models as `variantBy` and `version` see them.
pub(crate) fn described(sources: &BTreeMap<String, Source>) -> impl Iterator<Item = Described<'_>> {
    (sources.iter()).map(|(name, source)| {
        let package = source.package.as_ref();
        (
            name.as_str(),
            package.map(|p| (p.version.as_str(), &p.data)),
        )
    })
}

fn one(
    cx: &CompileCx<'_>,
    model: Option<&str>,
    package: Option<&str>,
    sha256: Option<&str>,
) -> Result<Option<Source>, String> {
    match (model, package) {
        (Some(file), None) => Ok(Some(Source {
            file: file.to_owned(),
            sha256: sha256.map(str::to_owned),
            package: None,
        })),
        (None, Some(path)) => self::package(cx, path, sha256).map(Some),
        (None, None) if sha256.is_some() => Err("sha256 needs model or package".into()),
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err("give model or package, not both".into()),
    }
}

/// The package in bundle file `path`, checked against `sha256`.
fn package(cx: &CompileCx<'_>, path: &str, sha256: Option<&str>) -> Result<Source, String> {
    let bytes = cx.file_bytes(path)?;
    pinned(path, bytes, sha256)?;
    let at = |e: String| format!("package '{path}': {e}");
    let text = std::str::from_utf8(bytes).map_err(|e| at(e.to_string()))?;
    let mut value: Value = decyra_sdk::data_file::parse(path, text).map_err(at)?;
    let format = (value.as_object_mut()).and_then(|o| o.remove("format"));
    if format.as_ref().and_then(Value::as_str) != Some("onnx") {
        let format = format.map_or_else(|| "missing".to_owned(), |f| f.to_string());
        return Err(at(format!("no ONNX package (format {format})")));
    }
    let m: Manifest = serde_json::from_value(value).map_err(|e| at(e.to_string()))?;
    let file = variants::beside(path, &m.model)
        .ok_or_else(|| at(format!("'{}' leaves the bundle", m.model)))?;
    Ok(Source {
        file,
        sha256: Some(m.sha256),
        package: Some(Package {
            version: m.version,
            data: m.data,
            signature: Signature {
                opset: m.opset,
                inputs: m.inputs,
                outputs: m.outputs,
            },
        }),
    })
}

/// The SHA-256 of a file's content, which must be the pinned one if any.
pub(crate) fn pinned(file: &str, bytes: &[u8], sha256: Option<&str>) -> Result<String, String> {
    let actual = sha256_hex(bytes);
    match sha256 {
        Some(pinned) if !actual.eq_ignore_ascii_case(pinned) => Err(format!(
            "'{file}': sha256 {actual} is not the pinned {pinned}"
        )),
        _ => Ok(actual),
    }
}
