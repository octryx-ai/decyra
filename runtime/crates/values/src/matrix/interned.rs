//! Equal column tables are one spec: two typed names, two `data` steps or
//! two scripts that declare the same table get the same object, so a copy
//! between them keeps its rows instead of storing them anew. Only live
//! specs are kept; a spec no matrix holds any more is forgotten.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

use serde_json::Value;

use super::spec::{Inner, MatrixSpec};

type Specs = HashMap<String, Weak<Inner>>;

static SPECS: LazyLock<Mutex<Specs>> = LazyLock::new(Mutex::default);

fn specs() -> MutexGuard<'static, Specs> {
    SPECS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The live spec of a table equal to `table`, else the one `parse` gives.
pub(super) fn interned(
    table: &Value,
    parse: impl FnOnce() -> Result<MatrixSpec, String>,
) -> Result<MatrixSpec, String> {
    let mut key = String::new();
    canonical(table, &mut key);
    if let Some(inner) = specs().get(&key).and_then(Weak::upgrade) {
        return Ok(MatrixSpec(inner));
    }
    let spec = parse()?;
    let mut specs = specs();
    // Another thread may have parsed the same table meanwhile.
    if let Some(inner) = specs.get(&key).and_then(Weak::upgrade) {
        return Ok(MatrixSpec(inner));
    }
    specs.retain(|_, kept| kept.strong_count() > 0);
    specs.insert(key, Arc::downgrade(&spec.0));
    Ok(spec)
}

/// `value` as JSON text with the keys of every record sorted, so tables
/// that differ only in key order are equal.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(fields) => {
            let mut sorted: Vec<_> = fields.iter().collect();
            sorted.sort_unstable_by(|a, b| a.0.cmp(b.0));
            out.push('{');
            for (key, value) in sorted {
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(value, out);
                out.push(',');
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for item in items {
                canonical(item, out);
                out.push(',');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}
