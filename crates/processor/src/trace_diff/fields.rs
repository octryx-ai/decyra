//! The differing fields of two step values, as dotted paths.

use serde_json::{Value, json};

use super::Ignore;

/// `{field, a, b}`; a side without the field has no value.
pub(super) fn field(path: &str, a: Option<&Value>, b: Option<&Value>) -> Value {
    let mut found = json!({"field": path});
    if let Some(a) = a {
        found["a"] = a.clone();
    }
    if let Some(b) = b {
        found["b"] = b.clone();
    }
    found
}

/// Every field (dotted path below `path`) where `a` and `b` differ, onto
/// `out`; `partial` compares only the fields `b` has. Two lists of one
/// length are compared item by item, others as a whole. A path `ignore`
/// matches is left out with everything below it.
pub(super) fn collect(
    a: &Value,
    b: &Value,
    path: &str,
    partial: bool,
    ignore: &Ignore,
    out: &mut Vec<Value>,
) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (key, ours) in x {
                let at = join(path, key);
                match y.get(key) {
                    _ if ignore.field(&at) => {}
                    Some(theirs) => collect(ours, theirs, &at, partial, ignore, out),
                    None if !partial => out.push(field(&at, Some(ours), None)),
                    None => {}
                }
            }
            for (key, theirs) in y.iter().filter(|(k, _)| !x.contains_key(*k)) {
                let at = join(path, key);
                if !ignore.field(&at) {
                    out.push(field(&at, None, Some(theirs)));
                }
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (ours, theirs)) in x.iter().zip(y).enumerate() {
                let at = join(path, &i.to_string());
                if !ignore.field(&at) {
                    collect(ours, theirs, &at, partial, ignore, out);
                }
            }
        }
        _ if a == b => {}
        _ => out.push(field(path, Some(a), Some(b))),
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}
