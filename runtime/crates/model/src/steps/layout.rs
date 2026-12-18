//! What the check of a step pipeline resolves: per step its contract,
//! value type and inputs bound to slots.

use serde_json::Value;

use crate::contract::{Contract, ValueType};

/// Where a value comes from, resolved at load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    Event(Vec<String>),
    Meta(Vec<String>),
    /// The value of step (and plan node) `index`, below `path`.
    Step {
        index: usize,
        path: Vec<String>,
    },
}

/// An input of a step bound to its slot, with the type found there.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub input: String,
    pub slot: Slot,
    pub found: ValueType,
    /// Every slot when the input is a list of references (`[a, b.c]`);
    /// empty for a single reference (`slot`).
    pub list: Vec<Slot>,
}

/// What the check resolved for one step.
#[derive(Debug, Clone)]
pub struct StepLayout {
    pub name: String,
    pub contract: Contract,
    /// The type of the step's value.
    pub value: ValueType,
    pub inputs: Vec<Binding>,
}

impl Binding {
    /// A list input bound to `slots`; the first stands for the input.
    pub fn of_list(input: &str, slots: Vec<Slot>) -> Self {
        Self {
            input: input.to_owned(),
            slot: slots.first().cloned().unwrap_or(Slot::Event(Vec::new())),
            found: ValueType::List,
            list: slots,
        }
    }
}

impl Slot {
    /// The expression reading the slot (`event.a`, `nodes.country.code`).
    pub fn expression(&self, layout: &[StepLayout]) -> String {
        let (root, path) = match self {
            Self::Event(path) => ("event".to_owned(), path),
            Self::Meta(path) => ("meta".to_owned(), path),
            Self::Step { index, path } => (format!("nodes.{}", layout[*index].name), path),
        };
        path.iter().fold(root, |text, field| {
            if super::is_value_name(field)
                || field.chars().all(|c| c.is_ascii_alphabetic() || c == '_')
            {
                format!("{text}.{field}")
            } else {
                format!("{text}[{}]", Value::String(field.clone()))
            }
        })
    }
}
