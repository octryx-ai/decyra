//! Where a bundle calls each formula function: the `formula` steps of its
//! pipelines (their formula and set texts, at the place each step is
//! written, `authoredAt`) and the formula bodies of its library functions.
//! For the catalog and the glossary of a bundle (`usedBy`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::parser::{self, Expr, Kind};
use crate::registry::{Function, Impl};

/// Function name (upper case) → the places that call it, sorted.
pub fn used_by(
    files: &BTreeMap<String, String>,
    library: &[Function],
) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (path, text) in files.iter().filter(|(p, _)| pipeline(p)) {
        for doc in text.split("\n---\n") {
            let Ok(value) = decyra_model::data_file::parse(path, doc) else {
                continue;
            };
            steps(&value, &mut out);
        }
    }
    for f in library {
        let parsed: Option<Value>;
        let mut texts: Vec<&str> = Vec::new();
        match &f.implementation {
            Impl::Formula(body) => texts.push(body),
            Impl::Set(body) => {
                parsed = serde_json::from_str(body).ok();
                strings(parsed.as_ref(), &mut texts);
            }
            _ => continue,
        }
        let place = format!("function {}", f.name);
        for name in texts.iter().flat_map(|t| calls(t)) {
            out.entry(name).or_default().insert(place.clone());
        }
    }
    out.into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

/// A file with pipelines (the compiled form, or a bundle's own).
pub fn pipeline(path: &str) -> bool {
    let yaml = std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"));
    yaml && !crate::library::is_library(path)
}

/// Every `formula` step in `value`, with the functions its texts call.
fn steps(value: &Value, out: &mut BTreeMap<String, BTreeSet<String>>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(step)) = map.get("formula")
                && step.contains_key("name")
            {
                let place = place(step);
                let mut texts = Vec::new();
                for key in ["formula", "set"] {
                    strings(step.get(key), &mut texts);
                }
                for name in texts.iter().flat_map(|t| calls(t)) {
                    out.entry(name).or_default().insert(place.clone());
                }
            }
            map.values().for_each(|v| steps(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| steps(v, out)),
        _ => {}
    }
}

/// `file:line (step)` where the step is written, else its name.
pub fn place(step: &serde_json::Map<String, Value>) -> String {
    let name = step.get("name").and_then(Value::as_str).unwrap_or_default();
    let at = step
        .get("authoredAt")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let file_line: Vec<&str> = at
        .split(' ')
        .next()
        .unwrap_or_default()
        .split(':')
        .collect();
    match file_line.as_slice() {
        [file, line, ..] => format!("{file}:{line} ({name})"),
        _ => name.to_owned(),
    }
}

/// Every text in `value`, map keys too (an `elif` condition is a key).
fn strings<'v>(value: Option<&'v Value>, out: &mut Vec<&'v str>) {
    match value {
        Some(Value::String(text)) => out.push(text),
        Some(Value::Array(items)) => items.iter().for_each(|v| strings(Some(v), out)),
        Some(Value::Object(map)) => map.iter().for_each(|(k, v)| {
            out.push(k);
            strings(Some(v), out);
        }),
        _ => {}
    }
}

/// The functions a formula text calls (none when it does not parse); an
/// `each` template's text is read with its `{name}` placeholders filled.
fn calls(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(expr) = parser::parse(text).or_else(|_| parser::parse(&filled(text))) else {
        return out;
    };
    let mut stack: Vec<&Expr> = vec![&expr];
    while let Some(e) = stack.pop() {
        match &e.kind {
            Kind::Neg(x) => stack.push(x),
            Kind::Binary(_, a, b) => stack.extend([&**a, &**b]),
            Kind::Call(name, args) => {
                out.insert(name.to_ascii_uppercase());
                stack.extend(args);
            }
            _ => {}
        }
    }
    out
}

/// `text` with each `{name}` placeholder replaced by a plain name.
fn filled(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if is_placeholder(&after[..close]) => {
                out.push('p');
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_placeholder(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}
