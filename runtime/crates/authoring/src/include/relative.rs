//! References relative to their file: in a library document a text that
//! starts with `./` or `../` (a table reference `./models/u20.yaml#`, a
//! file) names a path next to the file it is written in — the included
//! file for included content — and becomes the bundle path. Other texts
//! keep naming a path from the bundle root.

use std::collections::BTreeMap;

use decyra_model::Code;
use serde_json::Value;

use super::normal;
use crate::fields::Problems;
use crate::source::Doc;

/// Rewrites the relative references of `doc`; `prefixes` are the shared
/// folders (normalised, ending in `/`), whose files lie at the bundle root.
pub(crate) fn rewrite(doc: &mut Doc, prefixes: &[String], p: &mut Problems) {
    if !any(&doc.value) {
        return;
    }
    let mut found = Vec::new();
    collect(&doc.value, "", &mut found);
    let mut paths = BTreeMap::new();
    for (path, text) in found {
        let src = doc.src(&path);
        let base = src.within.as_ref().map_or(&doc.file, |w| &w.file);
        if let Some(bundle) = bundle_path(base, &text, prefixes) {
            paths.insert(path, bundle);
        } else {
            let message = format!("'{text}': outside the solution and its shared folders");
            p.push(src.problem(Code::Authoring, message));
        }
    }
    replace(&mut doc.value, "", &paths);
}

/// Whether `text` names a path relative to its file.
fn relative(text: &str) -> bool {
    (text.starts_with("./") || text.starts_with("../")) && !text.contains(char::is_whitespace)
}

/// `path` of `base`'s folder as the bundle names it (`#…` kept).
fn bundle_path(base: &str, text: &str, prefixes: &[String]) -> Option<String> {
    let (file, pointer) = match text.split_once('#') {
        Some((file, pointer)) => (file, Some(pointer)),
        None => (text, None),
    };
    let dir = base.rsplit_once('/').map_or("", |(dir, _)| dir);
    // A file at the bundle root (no dir, e.g. a unit's calc.yaml) must not
    // produce a leading slash, which `normal` rejects.
    let combined = if dir.is_empty() {
        file.to_owned()
    } else {
        format!("{dir}/{file}")
    };
    let joined = normal(&combined)?;
    let bundle = match prefixes.iter().find(|p| joined.starts_with(p.as_str())) {
        Some(prefix) => joined[prefix.len()..].to_owned(),
        None if joined == ".." || joined.starts_with("../") => return None,
        None => joined,
    };
    Some(pointer.map_or_else(|| bundle.clone(), |pointer| format!("{bundle}#{pointer}")))
}

/// Whether `value` holds a relative text (no paths built for the many
/// documents without one).
fn any(value: &Value) -> bool {
    match value {
        Value::String(text) => relative(text),
        Value::Array(items) => items.iter().any(any),
        Value::Object(map) => map.values().any(any),
        _ => false,
    }
}

/// Every relative text with its path (`a.b[0].c`, as `At` writes it).
fn collect(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(text) if relative(text) => out.push((path.to_owned(), text.clone())),
        Value::Array(items) => (items.iter().enumerate())
            .for_each(|(i, item)| collect(item, &format!("{path}[{i}]"), out)),
        Value::Object(map) => map.iter().for_each(|(k, v)| collect(v, &key(path, k), out)),
        _ => {}
    }
}

fn replace(value: &mut Value, path: &str, paths: &BTreeMap<String, String>) {
    match value {
        Value::String(text) => {
            if let Some(bundle) = paths.get(path) {
                bundle.clone_into(text);
            }
        }
        Value::Array(items) => (items.iter_mut().enumerate())
            .for_each(|(i, item)| replace(item, &format!("{path}[{i}]"), paths)),
        Value::Object(map) => map
            .iter_mut()
            .for_each(|(k, v)| replace(v, &key(path, k), paths)),
        _ => {}
    }
}

fn key(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}
