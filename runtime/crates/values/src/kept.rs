//! Values compiled from a table (a `data` step's file, the same object on
//! every run), kept per engine by the table's address. The table is kept
//! too, so its address cannot name another table while kept.

use std::sync::{Arc, Mutex, PoisonError};

use rhai::Dynamic;
use rustc_hash::FxHashMap;

use crate::table::Table;

pub struct Kept<T>(Mutex<FxHashMap<usize, (Table, T)>>);

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Kept<T> {
    /// Tables kept at once; a full cache starts again empty.
    const MAX: usize = 4096;

    /// `compile(def)`, kept when `def` is a table.
    pub fn get<E>(
        &self,
        def: &Dynamic,
        compile: impl Fn(&Dynamic) -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(table) = def.read_lock::<Table>().map(|t| t.clone()) else {
            return compile(def);
        };
        let key = Arc::as_ptr(&table.0) as usize;
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, value)) = kept.get(&key) {
            return Ok(value.clone());
        }
        let value = compile(def)?;
        if kept.len() >= Self::MAX {
            kept.clear();
        }
        kept.insert(key, (table, value.clone()));
        Ok(value)
    }
}
