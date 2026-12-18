//! Loading a model once: parse the ONNX file, check every declared input
//! (name, element type, shape) against the model, fix the shapes, optimise
//! and plan. The plan runs on the calling thread; tract's multithreaded
//! matrix products are a cargo feature this crate does not enable, so one
//! call uses one core and starts no threads.
//!
//! Plans are shared: one per model content (SHA-256) and declared inputs,
//! held while a compiled pipeline holds it. A new revision with the same
//! bytes reuses it; the last revision that drops it frees it.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use tract_onnx::prelude::{
    DatumType, Framework as _, InferenceFact, InferenceModelExt as _, IntoRunnable as _, TDim,
    TypedRunnableModel,
};
use tract_onnx::tract_hir::infer::Factoid as _;

use crate::config::DType;
use crate::signature::{self, Signature};

/// A declared model input: its name, element type and shape.
pub(crate) struct Declared<'a> {
    pub name: &'a str,
    pub dtype: DType,
    pub shape: &'a [usize],
}

/// A model ready to run, with its inputs in model order, its outputs and
/// the signature its protobuf states.
pub(crate) struct Model {
    pub plan: Arc<TypedRunnableModel>,
    pub inputs: Vec<String>,
    pub outputs: Vec<Output>,
    pub signature: Signature,
}

/// A model output: its name and fixed shape.
pub(crate) struct Output {
    pub name: String,
    pub shape: Vec<usize>,
}

static HELD: LazyLock<Mutex<HashMap<String, Weak<Model>>>> = LazyLock::new(Mutex::default);

/// Plans of the model with this SHA-256 that compiled pipelines hold
/// (one per set of declared inputs).
pub fn held(sha256: &str) -> usize {
    HELD.lock().map_or(0, |held| {
        (held.iter())
            .filter(|(key, model)| key.starts_with(sha256) && model.strong_count() > 0)
            .count()
    })
}

/// The model of `bytes` (SHA-256 `sha`) with `declared` inputs: the one
/// already held, or parsed, checked and optimised now.
pub(crate) fn shared(bytes: &[u8], sha: &str, declared: &[Declared]) -> Result<Arc<Model>, String> {
    let key = declared.iter().fold(sha.to_owned(), |key, d| {
        format!("{key}|{}:{:?}{:?}", d.name, d.dtype, d.shape)
    });
    let mut held = HELD.lock().map_err(|_| "model cache poisoned")?;
    held.retain(|_, model| model.strong_count() > 0);
    if let Some(model) = held.get(&key).and_then(Weak::upgrade) {
        return Ok(model);
    }
    // Loading under the lock: two revisions of the same model wait for one load.
    let model = Arc::new(load(bytes, declared)?);
    held.insert(key, Arc::downgrade(&model));
    Ok(model)
}

fn load(bytes: &[u8], declared: &[Declared]) -> Result<Model, String> {
    let onnx = tract_onnx::onnx();
    let proto = (onnx.proto_model_for_read(&mut &bytes[..]))
        .map_err(|e| format!("model cannot be read: {e:#}"))?;
    let signature = signature::of_proto(&proto);
    let mut model =
        (onnx.model_for_proto_model(&proto)).map_err(|e| format!("model cannot be read: {e:#}"))?;
    let outlets = model.input_outlets().map_err(|e| e.to_string())?.to_vec();
    let inputs: Vec<String> = (outlets.iter())
        .map(|o| model.node(o.node).name.clone())
        .collect();
    for d in declared {
        if !inputs.iter().any(|name| name == d.name) {
            return Err(format!(
                "inputs: the model has no input '{}'; it has {inputs:?}",
                d.name
            ));
        }
    }
    for (i, name) in inputs.iter().enumerate() {
        let d = (declared.iter().find(|d| d.name == name))
            .ok_or_else(|| format!("inputs: model input '{name}' is not declared"))?;
        let fact = model.input_fact(i).map_err(|e| e.to_string())?;
        check(d, fact)?;
        let fixed = InferenceFact::dt_shape(datum(d.dtype), d.shape);
        model.set_input_fact(i, fixed).map_err(|e| e.to_string())?;
    }
    let typed = model
        .into_optimized()
        .map_err(|e| format!("model cannot be prepared: {e:#}"))?;
    let outputs = outputs(&typed)?;
    let plan = typed
        .into_runnable()
        .map_err(|e| format!("model cannot be planned: {e:#}"))?;
    Ok(Model {
        plan,
        inputs,
        outputs,
        signature,
    })
}

/// The declared type and shape fit what the model says about the input;
/// a dimension the model leaves open (e.g. a named batch) takes any size.
fn check(d: &Declared, fact: &InferenceFact) -> Result<(), String> {
    let at = |what: String| format!("input '{}': {what}", d.name);
    if let Some(dt) = fact.datum_type.concretize()
        && dt != datum(d.dtype)
    {
        return Err(at(format!(
            "dtype {:?} does not fit the model's {dt:?}",
            d.dtype
        )));
    }
    if fact.shape.is_open() {
        return Ok(());
    }
    let dims: Vec<Option<i64>> = (fact.shape.dims())
        .map(|dim| dim.concretize().and_then(|d: TDim| d.to_i64().ok()))
        .collect();
    let fits = dims.len() == d.shape.len()
        && (dims.iter().zip(d.shape))
            .all(|(model, &own)| model.is_none_or(|m| usize::try_from(m) == Ok(own)));
    if fits {
        return Ok(());
    }
    let model: Vec<String> = (dims.iter())
        .map(|d| d.map_or_else(|| "?".to_owned(), |d| d.to_string()))
        .collect();
    Err(at(format!(
        "shape {:?} does not fit the model's [{}]",
        d.shape,
        model.join(", ")
    )))
}

fn outputs(typed: &tract_onnx::prelude::TypedModel) -> Result<Vec<Output>, String> {
    let outlets = typed.output_outlets().map_err(|e| e.to_string())?;
    (outlets.iter())
        .map(|&outlet| {
            let name = (typed.outlet_label(outlet))
                .map_or_else(|| typed.node(outlet.node).name.clone(), str::to_owned);
            let fact = typed.outlet_fact(outlet).map_err(|e| e.to_string())?;
            let shape = (fact.shape.as_concrete())
                .ok_or_else(|| format!("output '{name}': shape {:?} is not fixed", fact.shape))?
                .to_vec();
            Ok(Output { name, shape })
        })
        .collect()
}

pub(crate) fn datum(dtype: DType) -> DatumType {
    match dtype {
        DType::Float32 => DatumType::F32,
        DType::Float64 => DatumType::F64,
        DType::Int32 => DatumType::I32,
        DType::Int64 => DatumType::I64,
        DType::Bool => DatumType::Bool,
    }
}
