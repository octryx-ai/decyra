//! What a datasource offers. Node modules ask for a capability, not a type,
//! so a `lookup` works on any datasource that provides a `StateStore`.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use crate::cache::RecordCache;
use crate::queue::Publisher;
use crate::state::StateStore;

#[derive(Clone, Default)]
pub struct Connection {
    pub state: Option<Arc<dyn StateStore>>,
    pub publisher: Option<Arc<dyn Publisher>>,
    /// Copies of another datasource's records (`cache` of a datasource).
    pub cache: Option<Arc<dyn RecordCache>>,
    /// The verified generations of what the datasource delivers.
    pub generations: Option<Arc<crate::Generations>>,
    /// Module-specific handles, e.g. the queue client a trigger consumes
    /// from or the rule sets a node decides with; at most one per type.
    pub native: Vec<Arc<dyn Any + Send + Sync>>,
}

/// A native handle a simulation puts on every connection it compiles on:
/// a module that could act on the store through a native handle of its own
/// (past `state`, which the simulation overlays) uses `state` instead.
pub struct Simulation;

/// A native handle on every connection whose values are encrypted
/// (`encryption`): a module that would write through a native handle of its
/// own, past the encryption of `state`, uses `state` or refuses.
pub struct Encrypted;

impl Connection {
    /// The module-specific handle of type `T`, if there is one.
    pub fn native<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.native
            .iter()
            .find_map(|handle| handle.clone().downcast().ok())
    }
}

/// Connections by datasource name, one per datasource of a revision.
#[derive(Clone, Default)]
pub struct Connections(HashMap<String, Connection>);

impl Connections {
    pub fn insert(&mut self, name: impl Into<String>, connection: Connection) {
        self.0.insert(name.into(), connection);
    }

    pub fn get(&self, name: &str) -> Option<&Connection> {
        self.0.get(name)
    }

    /// Every connection with its datasource name.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Connection)> {
        self.0.iter()
    }
}
