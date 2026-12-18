//! The signature of an ONNX model: the opset of the default domain, the
//! graph inputs (without initializers) and outputs, each with element type
//! and shape (a number, a dimension name, or `null` when open), in model
//! order. A model package names it; the the producer module reads it from the
//! same protobuf fields when it imports the model. At load, a package's
//! signature must be the model's, and the step's declaration must fit it.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use tract_onnx::pb;
use tract_onnx::pb::tensor_shape_proto::dimension::Value as DimValue;
use tract_onnx::pb::type_proto::Value as TypeValue;

use crate::model::Declared;

#[derive(Deserialize, Serialize, PartialEq, Eq, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Signature {
    pub opset: Option<i64>,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
}

/// A model input or output; `dtype` and `shape` are `None` for a value that
/// is not a tensor, `shape` alone when the model leaves the rank open.
#[derive(Deserialize, Serialize, PartialEq, Eq, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Port {
    pub name: String,
    #[serde(default)]
    pub dtype: Option<String>,
    #[serde(default)]
    pub shape: Option<Vec<Option<Dim>>>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Debug, Clone)]
#[serde(untagged)]
pub(crate) enum Dim {
    Fixed(i64),
    Named(String),
}

/// The signature the protobuf of a model states.
pub(crate) fn of_proto(proto: &pb::ModelProto) -> Signature {
    let opset = (proto.opset_import.iter())
        .find(|o| o.domain.is_empty() || o.domain == "ai.onnx")
        .map(|o| o.version);
    let Some(graph) = &proto.graph else {
        return Signature {
            opset,
            inputs: Vec::new(),
            outputs: Vec::new(),
        };
    };
    let constants: HashSet<&str> = graph.initializer.iter().map(|t| t.name.as_str()).collect();
    Signature {
        opset,
        inputs: (graph.input.iter())
            .filter(|i| !constants.contains(i.name.as_str()))
            .map(port)
            .collect(),
        outputs: graph.output.iter().map(port).collect(),
    }
}

fn port(value: &pb::ValueInfoProto) -> Port {
    let tensor = (value.r#type.as_ref()).and_then(|t| t.value.as_ref());
    let Some(TypeValue::TensorType(tensor)) = tensor else {
        return Port {
            name: value.name.clone(),
            dtype: None,
            shape: None,
        };
    };
    let dims = |s: &pb::TensorShapeProto| {
        (s.dim.iter())
            .map(|d| match &d.value {
                Some(DimValue::DimValue(n)) => Some(Dim::Fixed(*n)),
                Some(DimValue::DimParam(name)) => Some(Dim::Named(name.clone())),
                None => None,
            })
            .collect()
    };
    Port {
        name: value.name.clone(),
        dtype: Some(dtype(tensor.elem_type)),
        shape: tensor.shape.as_ref().map(dims),
    }
}

/// ONNX `TensorProto.DataType` names as the signature writes them.
fn dtype(code: i32) -> String {
    const NAMES: [&str; 17] = [
        "type0",
        "float32",
        "uint8",
        "int8",
        "uint16",
        "int16",
        "int32",
        "int64",
        "string",
        "bool",
        "float16",
        "float64",
        "uint32",
        "uint64",
        "complex64",
        "complex128",
        "bfloat16",
    ];
    (usize::try_from(code).ok())
        .and_then(|i| NAMES.get(i))
        .map_or_else(|| format!("type{code}"), |name| (*name).to_owned())
}

/// Where a package's signature differs from the model's, if anywhere.
pub(crate) fn mismatch(package: &Signature, model: &Signature) -> Option<String> {
    if package.opset != model.opset {
        return Some(format!(
            "opset {} is not the model's {}",
            opset(package.opset),
            opset(model.opset)
        ));
    }
    for (what, ours, theirs) in [
        ("inputs", &package.inputs, &model.inputs),
        ("outputs", &package.outputs, &model.outputs),
    ] {
        if ours != theirs {
            return Some(format!(
                "{what} [{}] are not the model's [{}]",
                ports(ours),
                ports(theirs)
            ));
        }
    }
    None
}

fn opset(opset: Option<i64>) -> String {
    opset.map_or_else(|| "none".to_owned(), |o| o.to_string())
}

fn ports(ports: &[Port]) -> String {
    let port = |p: &Port| {
        let shape = p
            .shape
            .as_ref()
            .map_or_else(|| "?".to_owned(), |s| shape(s));
        format!("{} {} {shape}", p.name, p.dtype.as_deref().unwrap_or("?"))
    };
    ports.iter().map(port).collect::<Vec<_>>().join(", ")
}

fn shape(dims: &[Option<Dim>]) -> String {
    let dim = |d: &Option<Dim>| match d {
        Some(Dim::Fixed(n)) => n.to_string(),
        Some(Dim::Named(name)) => name.clone(),
        None => "?".to_owned(),
    };
    format!("[{}]", dims.iter().map(dim).collect::<Vec<_>>().join(", "))
}

/// The step's declared inputs and outputs fit the signature: the same
/// inputs, each with the signature's element type and a shape that keeps
/// every fixed dimension; every output the step names exists.
pub(crate) fn check(
    sig: &Signature,
    declared: &[Declared],
    outputs: &[&str],
) -> Result<(), String> {
    let names = |ports: &[Port]| ports.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    if let Some(port) = (sig.inputs.iter()).find(|p| !declared.iter().any(|d| d.name == p.name)) {
        return Err(format!(
            "inputs: package input '{}' is not declared",
            port.name
        ));
    }
    for d in declared {
        let port = (sig.inputs.iter())
            .find(|p| p.name == d.name)
            .ok_or_else(|| {
                let has = names(&sig.inputs);
                format!(
                    "inputs: the package has no input '{}'; it has {has:?}",
                    d.name
                )
            })?;
        fits(d, port).map_err(|e| format!("input '{}': {e}", d.name))?;
    }
    if let Some(name) = (outputs.iter()).find(|o| !sig.outputs.iter().any(|p| p.name == **o)) {
        let has = names(&sig.outputs);
        return Err(format!(
            "outputs: the package has no output '{name}'; it has {has:?}"
        ));
    }
    Ok(())
}

fn fits(d: &Declared, port: &Port) -> Result<(), String> {
    let theirs = port.dtype.as_deref().unwrap_or("no tensor");
    if theirs != d.dtype.name() {
        return Err(format!(
            "dtype {} does not fit the package's {theirs}",
            d.dtype.name()
        ));
    }
    let Some(dims) = &port.shape else {
        return Ok(());
    };
    let fixed = |dim: &Option<Dim>, own: usize| match dim {
        Some(Dim::Fixed(n)) => usize::try_from(*n) == Ok(own),
        _ => true,
    };
    if dims.len() == d.shape.len() && dims.iter().zip(d.shape).all(|(m, &o)| fixed(m, o)) {
        return Ok(());
    }
    Err(format!(
        "shape {:?} does not fit the package's {}",
        d.shape,
        shape(dims)
    ))
}
