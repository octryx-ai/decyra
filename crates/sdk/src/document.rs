//! The binary document format: one format byte, then zstd over canonical
//! JSON (sorted keys, no spaces). Canonical, so equal values give equal bytes.

use serde_json::Value;

const FORMAT: u8 = 0x01;
const LEVEL: i32 = 3;

pub fn encode(value: &Value) -> Result<Vec<u8>, String> {
    let mut json = Vec::with_capacity(256);
    canonical(value, &mut json);
    let compressed = zstd::bulk::compress(&json, LEVEL).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(compressed.len() + 1);
    out.push(FORMAT);
    out.extend_from_slice(&compressed);
    Ok(out)
}

pub fn decode(bytes: &[u8]) -> Result<Value, String> {
    match bytes.split_first() {
        Some((&FORMAT, rest)) => {
            let json = zstd::stream::decode_all(rest).map_err(|e| e.to_string())?;
            serde_json::from_slice(&json).map_err(|e| e.to_string())
        }
        Some((other, _)) => Err(format!("unknown document format {other:#04x}")),
        None => Err("empty document".into()),
    }
}

/// JSON with object keys sorted by code point at every level. Needed even
/// though maps keep insertion order (`serde_json` with `preserve_order`).
pub fn canonical(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            out.push(b'{');
            for (i, (key, item)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_scalar(&Value::String(key.clone()), out);
                out.push(b':');
                canonical(item, out);
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                canonical(item, out);
            }
            out.push(b']');
        }
        scalar => write_scalar(scalar, out),
    }
}

fn write_scalar(value: &Value, out: &mut Vec<u8>) {
    // Writing into a Vec cannot fail.
    let _ = serde_json::to_writer(out, value);
}
