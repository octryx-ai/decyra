//! A layout is shared by runs. Variable writes stay local to each run.

use super::{Column, DecyraValue as Value, Matrix};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum SlotType {
    Untyped,
    Scalar(Column),
    Matrix(Matrix),
}

impl SlotType {
    fn initial(&self) -> Value {
        match self {
            Self::Untyped => Value::Blank,
            Self::Scalar(c) => c.initial().clone(),
            Self::Matrix(m) => Value::Matrix(m.conform(&Value::Blank)),
        }
    }

    fn store(&self, value: Value) -> Value {
        match self {
            Self::Untyped => value,
            Self::Scalar(c) => c.store(&value),
            Self::Matrix(m) => Value::Matrix(m.conform(&value)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layout(Arc<Schema>);

#[derive(Debug)]
struct Schema {
    names: HashMap<String, usize>,
    types: Vec<SlotType>,
    defaults: Vec<Value>,
}

impl Layout {
    pub fn new(fields: impl IntoIterator<Item = (String, SlotType)>) -> Result<Self, String> {
        let mut names = HashMap::new();
        let mut types = Vec::new();
        let mut defaults = Vec::new();
        for (name, kind) in fields {
            if name.is_empty() || names.insert(name, types.len()).is_some() {
                return Err("variable names must be nonempty and unique".into());
            }
            defaults.push(kind.initial());
            types.push(kind);
        }
        Ok(Self(Arc::new(Schema {
            names,
            types,
            defaults,
        })))
    }

    pub fn slot(&self, name: &str) -> Option<usize> {
        self.0.names.get(name).copied()
    }

    pub fn start(&self) -> Variables {
        Variables {
            layout: self.clone(),
            values: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Variables {
    layout: Layout,
    values: Vec<Option<Value>>,
}

impl Variables {
    pub fn initial(&self, slot: usize) -> Option<&Value> {
        self.layout.0.defaults.get(slot)
    }
    pub fn get(&self, slot: usize) -> Option<&Value> {
        self.values
            .get(slot)
            .and_then(Option::as_ref)
            .or_else(|| self.layout.0.defaults.get(slot))
    }

    pub fn coerce(&self, slot: usize, value: Value) -> Result<Value, String> {
        let kind = self
            .layout
            .0
            .types
            .get(slot)
            .ok_or("unknown variable slot")?;
        Ok(kind.store(value))
    }

    pub fn set(&mut self, slot: usize, value: Value) -> Result<(), String> {
        let stored = self.coerce(slot, value)?;
        let schema = &self.layout.0;
        if self.values.is_empty() {
            self.values.resize(schema.types.len(), None);
        }
        self.values[slot] = Some(stored);
        Ok(())
    }

    pub fn reset(&mut self) {
        self.values.clear();
    }
}
