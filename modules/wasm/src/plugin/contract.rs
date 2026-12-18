//! A plugin block's WIT contract as a platform block contract.

use decyra_sdk::contract::{Contract, Param, Port, ValueType};

use super::bindings::{ValueKind, WitContract, WitPort};

pub(crate) fn kind(kind: ValueKind) -> ValueType {
    match kind {
        ValueKind::Number => ValueType::Number,
        ValueKind::Text => ValueType::Text,
        ValueKind::Boolean => ValueType::Bool,
        ValueKind::List => ValueType::List,
        ValueKind::Vector => ValueType::Vector,
        ValueKind::Record => ValueType::Record,
        ValueKind::Any => ValueType::Any,
    }
}

/// The contract under the step name `name`.
pub(crate) fn of(name: &str, wit: &WitContract) -> Contract {
    let port = |p: &WitPort| Port {
        kind: kind(p.kind),
        optional: p.optional,
        description: Some(p.doc.clone()).filter(|d| !d.is_empty()),
    };
    let mut contract = Contract::new(name, wit.version.clone());
    contract.description = Some(wit.doc.clone()).filter(|d| !d.is_empty());
    contract.inputs = wit
        .inputs
        .iter()
        .map(|p| (p.name.clone(), port(p)))
        .collect();
    contract.outputs = wit
        .outputs
        .iter()
        .map(|p| (p.name.clone(), port(p)))
        .collect();
    for p in &wit.params {
        let mut param = Param::new(kind(p.kind));
        param.optional = p.optional;
        param.description = Some(p.doc.clone()).filter(|d| !d.is_empty());
        contract.params.insert(p.name.clone(), param);
    }
    contract
}
