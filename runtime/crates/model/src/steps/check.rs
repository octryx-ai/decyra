//! The load-time check of a step pipeline against the block contracts:
//! every input is bound to a value of an earlier step (or `event`/`meta`)
//! and resolved to a slot, types fit, parameters are literals of their
//! type (or expressions where allowed), required ones are set, and named
//! sources and tables exist. Problems point at the declaration.

use serde_json::Value;

use super::layout::{Binding, Slot, StepLayout};
use super::{INPUT_ROOTS, Step, split_reference};
use crate::bundle::Bundle;
use crate::contract::{Contract, Param, Refers, ValueType};
use crate::diagnostic::{Code, Diagnostic};
use crate::document::Resource;
use crate::pipeline::PipelineSpec;

/// Checks pipeline `resource`; `contract(i, step)` gives the contract of
/// step `i` or why there is none.
pub fn check(
    bundle: &Bundle,
    resource: &Resource<PipelineSpec>,
    contract: &dyn Fn(usize, &Step) -> Result<Contract, String>,
) -> Result<Vec<StepLayout>, Vec<Diagnostic>> {
    let mut cx = Cx {
        bundle,
        resource,
        layout: Vec::new(),
        problems: Vec::new(),
    };
    for (i, step) in resource.spec.steps.iter().enumerate() {
        match contract(i, step) {
            Ok(found) => cx.step(i, step, found),
            Err(why) => {
                cx.problem(Code::UnknownBlock, &format!("spec.steps[{i}]"), why);
                // Unknown: anything goes, so later steps report their own problems.
                let mut open = Contract::new(step.block_name(), "0.0.0");
                (open.other_params, open.open_outputs) = (true, true);
                cx.step(i, step, open);
            }
        }
    }
    if cx.problems.is_empty() {
        Ok(cx.layout)
    } else {
        Err(cx.problems)
    }
}

struct Cx<'a> {
    bundle: &'a Bundle,
    resource: &'a Resource<PipelineSpec>,
    layout: Vec<StepLayout>,
    problems: Vec<Diagnostic>,
}

impl Cx<'_> {
    fn problem(&mut self, code: Code, path: &str, message: String) {
        let origin = &self.resource.origin;
        let position = (self.bundle.sources.get(&origin.file))
            .and_then(|map| map.position(origin.document, path));
        let diagnostic = Diagnostic::new(code, origin, message);
        self.problems
            .push(diagnostic.located(&origin.file, position));
    }

    fn step(&mut self, index: usize, step: &Step, contract: Contract) {
        let at = format!("spec.steps[{index}].{}", step.block);
        let mut inputs = Vec::new();
        for (key, value) in &step.args {
            let path = format!("{at}.{key}");
            if let Some(port) = contract.inputs.get(key) {
                if let Some(binding) = self.bind(index, key, value, port.kind, &path) {
                    inputs.push(binding);
                }
            } else if let Some(param) = contract.params.get(key) {
                self.param(key, value, param, &path);
            } else if !contract.other_params {
                let known: Vec<&str> = (contract.inputs.keys().chain(contract.params.keys()))
                    .map(String::as_str)
                    .collect();
                let message = format!(
                    "{}: expected one of [{}], found '{key}'",
                    contract.name,
                    known.join(", ")
                );
                self.problem(Code::UnknownField, &path, message);
            }
        }
        self.missing(step, &contract, &at);
        self.needs(&contract, &at);
        self.layout.push(StepLayout {
            name: step.value_name().to_owned(),
            value: contract.value_type(&[]).unwrap_or(ValueType::Any),
            contract,
            inputs,
        });
    }

    /// An input: a reference to an earlier value of a fitting type.
    fn bind(
        &mut self,
        index: usize,
        input: &str,
        value: &Value,
        want: ValueType,
        path: &str,
    ) -> Option<Binding> {
        if let Value::Array(items) = value {
            return self.bind_list(index, input, items, want, path);
        }
        let text = value.as_str().unwrap_or_default();
        let Some((root, fields)) = split_reference(text) else {
            let found = if text.contains("${") {
                "an expression".to_owned()
            } else {
                format!("{value}")
            };
            let message = format!(
                "input '{input}': expected a value reference like `country.code`, found {found}"
            );
            self.problem(Code::TypeMismatch, path, message);
            return None;
        };
        let (slot, found) = self.resolve(root, &fields, index, path)?;
        let found = match found {
            Ok(found) => found,
            Err(why) => {
                self.problem(
                    Code::UnknownField,
                    path,
                    format!("input '{input}': value '{root}': {why}"),
                );
                return None;
            }
        };
        if !want.accepts(found) {
            let message = format!("input '{input}': expected {want}, found {found} (`{text}`)");
            self.problem(Code::TypeMismatch, path, message);
        }
        Some(Binding {
            input: input.to_owned(),
            slot,
            found,
            list: Vec::new(),
        })
    }

    /// A list input: every element a reference, the input takes a list.
    fn bind_list(
        &mut self,
        at: usize,
        input: &str,
        items: &[Value],
        want: ValueType,
        path: &str,
    ) -> Option<Binding> {
        if !want.accepts(ValueType::List) {
            let message = format!("input '{input}': expected {want}, found a list of references");
            self.problem(Code::TypeMismatch, path, message);
            return None;
        }
        let mut slots = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let at_item = format!("{path}[{i}]");
            slots.push(self.bind(at, input, item, ValueType::Any, &at_item)?.slot);
        }
        Some(Binding::of_list(input, slots))
    }

    /// The slot of a reference and the type found there (or why none).
    fn resolve(
        &mut self,
        root: &str,
        fields: &[&str],
        index: usize,
        path: &str,
    ) -> Option<(Slot, Result<ValueType, String>)> {
        let owned = fields.iter().map(|f| (*f).to_owned()).collect();
        Some(match root {
            "event" => (Slot::Event(owned), Ok(ValueType::Any)),
            "meta" => (Slot::Meta(owned), Ok(ValueType::Any)),
            _ => {
                let producer = self.producer(root, index, path)?;
                let found = self.layout[producer].contract.value_type(fields);
                let slot = Slot::Step {
                    index: producer,
                    path: owned,
                };
                (slot, found)
            }
        })
    }

    /// The earlier step producing `name`; a later or unknown one is a problem.
    fn producer(&mut self, name: &str, index: usize, path: &str) -> Option<usize> {
        if let Some(found) = self.layout.iter().position(|s| s.name == name) {
            return Some(found);
        }
        let steps = &self.resource.spec.steps;
        if let Some(later) = (index..steps.len()).find(|&i| steps[i].value_name() == name) {
            let message = format!(
                "value '{name}' is produced by a later step (step {})",
                later + 1
            );
            let declared = format!("spec.steps[{later}]");
            self.problem(Code::LateValue, path, message);
            self.problem(
                Code::LateValue,
                &declared,
                format!("value '{name}' is declared here"),
            );
            return None;
        }
        let mut known: Vec<&str> = INPUT_ROOTS.to_vec();
        known.extend(self.layout.iter().map(|s| s.name.as_str()));
        let message = format!("expected a value of [{}], found '{name}'", known.join(", "));
        self.problem(Code::UnknownValue, path, message);
        None
    }

    fn param(&mut self, key: &str, value: &Value, param: &Param, path: &str) {
        if let Some(text) = value.as_str().filter(|_| super::typed::scalar(param.kind)) {
            let problem = super::typed::problem(key, text, param);
            return problem
                .into_iter()
                .for_each(|m| self.problem(Code::TypeMismatch, path, m));
        }
        let expression = value.as_str().is_some_and(|t| t.contains("${"));
        if expression {
            if !param.dynamic {
                let message = format!(
                    "parameter '{key}': expected a literal {}, found an expression",
                    param.kind
                );
                self.problem(Code::TypeMismatch, path, message);
            }
            return;
        }
        if !(param.kind.admits(value) || value.is_null() && !param.required()) {
            let message = format!(
                "parameter '{key}': expected {}, found {}",
                param.kind,
                ValueType::of(value)
            );
            self.problem(Code::TypeMismatch, path, message);
            return;
        }
        let name = value.as_str().unwrap_or_default();
        match param.refers {
            Some(Refers::Source) if !self.bundle.datasources.contains_key(name) => {
                let message = format!("parameter '{key}': expected a datasource, found '{name}'");
                self.problem(Code::MissingRef, path, message);
            }
            Some(Refers::Table) if self.bundle.bytes(name).is_none() => {
                let message = format!("parameter '{key}': expected a bundle file, found '{name}'");
                self.problem(Code::MissingFile, path, message);
            }
            _ => {}
        }
    }

    fn missing(&mut self, step: &Step, contract: &Contract, at: &str) {
        for (name, port) in &contract.inputs {
            if !port.optional && !step.args.contains_key(name) {
                let message = format!("{}: expected input '{name}' ({})", contract.name, port.kind);
                self.problem(Code::MissingInput, at, message);
            }
        }
        for (name, param) in &contract.params {
            if param.required() && !step.args.contains_key(name) {
                let message = format!(
                    "{}: expected parameter '{name}' ({})",
                    contract.name, param.kind
                );
                self.problem(Code::MissingParam, at, message);
            }
        }
    }

    fn needs(&mut self, contract: &Contract, at: &str) {
        for source in &contract.needs.sources {
            if !self.bundle.datasources.contains_key(source) {
                let message = format!(
                    "{} needs datasource '{source}', which the bundle does not have",
                    contract.name
                );
                self.problem(Code::MissingRef, at, message);
            }
        }
        for table in &contract.needs.tables {
            if self.bundle.bytes(table).is_none() {
                let message = format!(
                    "{} needs file '{table}', which the bundle does not have",
                    contract.name
                );
                self.problem(Code::MissingFile, at, message);
            }
        }
    }
}
