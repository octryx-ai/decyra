//! Script state over typed defaults: a field table (name, type, default)
//! compiled once per revision into a `Schema`; `state(schema)` gives a
//! changeable record whose missing fields read as their default. Nothing is
//! built per run until a field is written: a state of thousands of fields
//! costs one empty overlay, not thousands of assignments
//! (`docs/concepts/script-state.md`).

mod schema;

use std::sync::Arc;

use rhai::{Array, Dynamic, EvalAltResult, INT, ImmutableString};

pub use schema::{FieldKind, Schema};

use crate::table::{Fields, Table};

/// A record over a schema: written fields in an overlay, the others read
/// as the schema's defaults; names outside the schema are kept too.
pub struct State {
    schema: Schema,
    /// One slot per schema field (empty: the default); allocated when a
    /// field is first written or a map or array field first read.
    values: Vec<Option<Dynamic>>,
    /// Fields outside the schema, by name.
    extra: rhai::Map,
}

impl State {
    pub fn new(schema: Schema) -> Self {
        Self {
            schema,
            values: Vec::new(),
            extra: rhai::Map::new(),
        }
    }

    /// The value of `name`: written, else its default, else `()`.
    pub fn get(&self, name: &str) -> Dynamic {
        match self.schema.fields().slot(name) {
            Some(slot) => own(self.at(slot)),
            None => self.extra.get(name).map_or(Dynamic::UNIT, own),
        }
    }

    /// For scripts: a map, array or matrix field is handed out shared, so
    /// that a method called on it (`s.m.f()`) changes the field itself.
    fn get_shared(&mut self, name: &str) -> Dynamic {
        if let Some(slot) = self.schema.fields().slot(name) {
            return self.slot_shared(slot);
        }
        self.extra.get_mut(name).map_or(Dynamic::UNIT, shared)
    }

    fn slot_shared(&mut self, slot: usize) -> Dynamic {
        let default = self.schema.default_at(slot);
        let written = matches!(self.values.get(slot), Some(Some(_)));
        if !(written || changeable(default)) {
            return default.clone();
        }
        if self.values.is_empty() {
            self.values = vec![None; self.schema.fields().len()];
        }
        shared(self.values[slot].get_or_insert_with(|| default.clone()))
    }

    /// Writes a field; a value read from another field is copied, so two
    /// fields never share one map or array.
    pub fn set(&mut self, name: &str, value: Dynamic) {
        let value = if value.is_shared() {
            value.flatten()
        } else {
            value
        };
        let Some(slot) = self.schema.fields().slot(name) else {
            self.extra.insert(name.into(), value);
            return;
        };
        if self.values.is_empty() {
            self.values = vec![None; self.schema.fields().len()];
        }
        self.values[slot] = Some(value);
    }

    fn at(&self, slot: usize) -> &Dynamic {
        match self.values.get(slot) {
            Some(Some(value)) => value,
            _ => self.schema.default_at(slot),
        }
    }

    /// Schema fields and other fields, each with its current value.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Dynamic)> {
        let names = self.schema.fields().names().iter();
        let fields = names
            .enumerate()
            .map(|(slot, n)| (n.as_str(), self.at(slot)));
        fields.chain(self.extra.iter().map(|(k, v)| (k.as_str(), v)))
    }

    pub fn len(&self) -> usize {
        self.schema.fields().len() + self.extra.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The state as a read-only table (a node's result): defaults included.
    pub fn freeze(&self) -> Dynamic {
        if self.extra.is_empty() {
            let fields: &Arc<Fields> = self.schema.fields();
            let values = (0..fields.len())
                .map(|slot| Some(Table::freeze(self.at(slot).clone())))
                .collect();
            return Table::record(fields.clone(), Arc::new(values));
        }
        Table::freeze(Dynamic::from_map(self.to_map()))
    }

    pub fn to_map(&self) -> rhai::Map {
        (self.entries()).map(|(k, v)| (k.into(), own(v))).collect()
    }

    /// Takes the fields of a map or map table (e.g. a former state handed
    /// on by a step).
    fn fill(&mut self, from: &Dynamic) -> Result<(), String> {
        let entries = crate::table::entries(from)
            .ok_or_else(|| format!("state: expected a map, found {}", from.type_name()))?;
        for (name, value) in entries {
            self.set(&name, value);
        }
        Ok(())
    }
}

/// A copy owns its fields: maps and arrays handed out shared
/// (`get_shared`) are copied, as `let b = a` copies a map.
impl Clone for State {
    fn clone(&self) -> Self {
        Self {
            schema: self.schema.clone(),
            values: (self.values.iter()).map(|v| v.as_ref().map(own)).collect(),
            extra: (self.extra.iter())
                .map(|(k, v)| (k.clone(), own(v)))
                .collect(),
        }
    }
}

/// `value` handed out shared (a changeable one is made shared first).
fn shared(value: &mut Dynamic) -> Dynamic {
    if changeable(value) && !value.is_shared() {
        *value = std::mem::take(value).into_shared();
    }
    value.clone()
}

/// Maps, arrays and matrices: values a method changes in place.
fn changeable(value: &Dynamic) -> bool {
    value.is_map() || value.is_array() || value.is::<crate::matrix::Matrix>()
}

/// A value of its own: a field handed out shared is copied.
fn own(value: &Dynamic) -> Dynamic {
    if value.is_shared() {
        value.flatten_clone()
    } else {
        value.clone()
    }
}

type Out<T> = Result<T, Box<EvalAltResult>>;

/// `state(schema)`, `state(schema, map)`, `s[name]` / `s.name` (read and
/// write), `keys`, `len`, `contains`, `to_map`; `len` of a schema.
pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_type_with_name::<Schema>("schema")
        .register_type_with_name::<State>("state")
        .register_fn("state", State::new)
        .register_fn("state", |schema: Schema, from: Dynamic| -> Out<State> {
            let mut state = State::new(schema);
            state.fill(&from)?;
            Ok(state)
        })
        .register_indexer_get(|s: &mut State, name: ImmutableString| s.get_shared(&name))
        .register_indexer_set(|s: &mut State, name: ImmutableString, v: Dynamic| {
            s.set(&name, v);
        })
        .register_fn("len", |s: &mut State| {
            INT::try_from(s.len()).unwrap_or(INT::MAX)
        })
        .register_fn("contains", |s: &mut State, name: ImmutableString| {
            s.schema.fields().slot(&name).is_some() || s.extra.contains_key(name.as_str())
        })
        .register_fn("keys", |s: &mut State| -> Array {
            s.entries().map(|(k, _)| k.into()).collect()
        })
        .register_fn("to_map", |s: &mut State| s.to_map())
        .register_fn("len", |s: &mut Schema| {
            INT::try_from(s.fields().len()).unwrap_or(INT::MAX)
        });
}
