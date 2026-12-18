//! The identity of a bundle independent of formatting: comments, layout,
//! quoting, block or flow style, key order and how documents are spread
//! over files do not change it; any change of meaning does.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::document::Kind;

/// One canonical line for a resource: kind, name and its spec as JSON with
/// sorted keys.
pub(crate) fn line(kind: Kind, name: &str, spec: &Value) -> String {
    let mut out = format!("{kind}\0{name}\0");
    canonical(spec, &mut out);
    out
}

/// sha256 over the sorted resource lines and the other files (path, bytes).
pub(crate) fn identity(mut lines: Vec<String>, others: &BTreeMap<String, &[u8]>) -> String {
    lines.sort_unstable();
    let mut hasher = Sha256::new();
    for line in &lines {
        hasher.update(line.as_bytes());
        hasher.update([0xff]);
    }
    for (path, bytes) in others {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(bytes);
        hasher.update([0xff]);
    }
    hex(&hasher.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// JSON with object keys sorted (`serde_json` may keep insertion order).
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}
