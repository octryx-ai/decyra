//! Reading authoring values with diagnostics: a place in a file (`At`)
//! and typed field access that reports a wrong shape where it is written.

use decyra_model::{Code, Diagnostic};
use serde_json::{Map, Value};

use crate::source::{Doc, Src};

/// A value's place: its file and its path in the document.
#[derive(Clone)]
pub(crate) struct At<'a> {
    pub doc: &'a Doc,
    pub path: String,
}

impl<'a> At<'a> {
    pub fn root(doc: &'a Doc) -> Self {
        Self {
            doc,
            path: String::new(),
        }
    }

    pub fn key(&self, key: &str) -> Self {
        let path = if self.path.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.path)
        };
        Self {
            doc: self.doc,
            path,
        }
    }

    pub fn index(&self, i: usize) -> Self {
        Self {
            doc: self.doc,
            path: format!("{}[{i}]", self.path),
        }
    }

    pub fn src(&self) -> Src {
        self.doc.src(&self.path)
    }

    pub fn problem(&self, code: Code, message: impl Into<String>) -> Diagnostic {
        self.src().problem(code, message)
    }
}

/// Collected problems of one compile; all are reported at once.
pub(crate) type Problems = Vec<Diagnostic>;

pub(crate) fn map<'v>(
    value: &'v Value,
    at: &At,
    p: &mut Problems,
) -> Option<&'v Map<String, Value>> {
    if let Value::Object(map) = value {
        Some(map)
    } else {
        p.push(at.problem(Code::Authoring, "expected a mapping"));
        None
    }
}

/// Reports every key of `map` that is not in `allowed`.
pub(crate) fn known_keys(map: &Map<String, Value>, allowed: &[&str], at: &At, p: &mut Problems) {
    for key in map.keys().filter(|k| !allowed.contains(&k.as_str())) {
        let message = format!(
            "unknown key '{key}'; expected one of [{}]",
            allowed.join(", ")
        );
        p.push(at.key(key).problem(Code::Authoring, message));
    }
}

pub(crate) fn text(
    map: &Map<String, Value>,
    key: &str,
    at: &At,
    p: &mut Problems,
) -> Option<String> {
    if let Value::String(text) = map.get(key)? {
        Some(text.clone())
    } else {
        p.push(
            at.key(key)
                .problem(Code::Authoring, format!("{key}: expected text")),
        );
        None
    }
}

pub(crate) fn number(
    map: &Map<String, Value>,
    key: &str,
    at: &At,
    p: &mut Problems,
) -> Option<u64> {
    let value = map.get(key)?;
    let found = value.as_u64();
    if found.is_none() {
        let message = format!("{key}: expected a whole number of at least 0");
        p.push(at.key(key).problem(Code::Authoring, message));
    }
    found
}

pub(crate) fn texts(
    map: &Map<String, Value>,
    key: &str,
    at: &At,
    p: &mut Problems,
) -> Option<Vec<String>> {
    let items = map.get(key)?;
    let found: Option<Vec<String>> = items.as_array().and_then(|items| {
        items
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect()
    });
    if found.is_none() {
        let message = format!("{key}: expected a list of texts");
        p.push(at.key(key).problem(Code::Authoring, message));
    }
    found
}

/// A name usable as a resource name (`[a-z0-9][a-z0-9_-]{0,62}`).
pub(crate) fn is_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}
