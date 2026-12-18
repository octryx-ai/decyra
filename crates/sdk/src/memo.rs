//! `memo(key, || expr)`: the value of `expr` computed once per key and
//! kept for the revision's scripts while the sources serve the same
//! generations. `expr` must be pure: a function of the key and of what the
//! revision holds (files, settings), so the key names what it depends on
//! (e.g. a digest). A new generation of any source ends every memo, a new
//! revision has its own; at most `Memo::MAX_ENTRIES` keys are kept at once.
//! Maps and lists are kept as read-only tables (`Table::freeze`): a hit
//! hands out a reference count under a read lock, not a deep copy.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use rhai::{Dynamic, Engine, EvalAltResult, FnPtr, NativeCallContext};

/// The values of one script engine (one revision).
#[derive(Default)]
pub struct Memo(RwLock<Kept>);

impl Memo {
    /// Keys kept at once; a full memo starts again empty.
    pub const MAX_ENTRIES: usize = 4096;
}

#[derive(Default)]
struct Kept {
    epoch: u64,
    values: HashMap<String, Dynamic>,
}

impl Memo {
    /// The kept value of `key` under the current generations; a table's
    /// clone is a reference count.
    fn get(&self, key: &str) -> Option<Dynamic> {
        let kept = self.0.read().unwrap_or_else(PoisonError::into_inner);
        (kept.epoch == crate::generation_epoch())
            .then(|| kept.values.get(key).cloned())
            .flatten()
    }

    /// `value` as it is kept (maps and lists frozen into tables); kept
    /// when the generations did not move since `epoch`.
    fn put(&self, epoch: u64, key: String, value: Dynamic) -> Dynamic {
        // A table, not a Rhai shared value: that takes a lock on every access.
        let value = crate::Table::freeze(value);
        let mut kept = self.0.write().unwrap_or_else(PoisonError::into_inner);
        kept.renew(crate::generation_epoch());
        if kept.epoch != epoch {
            return value;
        }
        if kept.values.len() >= Self::MAX_ENTRIES {
            tracing::warn!(keys = Self::MAX_ENTRIES, "memo full; starting again");
            kept.values.clear();
        }
        kept.values.insert(key, value.clone());
        value
    }

    /// Keys kept now (for tests and diagnostics).
    pub fn len(&self) -> usize {
        let kept = self.0.read().unwrap_or_else(PoisonError::into_inner);
        if kept.epoch == crate::generation_epoch() {
            kept.values.len()
        } else {
            0
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Kept {
    /// Drops what earlier generations computed.
    fn renew(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.values = HashMap::new();
        }
    }
}

/// The key by its type and printed form (`5` and `"5"` differ).
fn key_text(key: &Dynamic) -> String {
    format!("{}:{key}", key.type_name())
}

pub(crate) fn register(engine: &mut Engine, memo: &Arc<Memo>) {
    let memo = Arc::clone(memo);
    engine.register_fn(
        "memo",
        move |cx: NativeCallContext,
              key: Dynamic,
              expr: FnPtr|
              -> Result<Dynamic, Box<EvalAltResult>> {
            let key = key_text(&key);
            if let Some(value) = memo.get(&key) {
                return Ok(value);
            }
            let epoch = crate::generation_epoch();
            let value: Dynamic = expr.call_within_context(&cx, ())?;
            Ok(memo.put(epoch, key, value))
        },
    );
}
