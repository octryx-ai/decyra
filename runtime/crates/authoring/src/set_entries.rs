//! Where each entry of a list-form formula set is written, in the order the
//! formula module expands them (`modules/formula/src/config/groups.rs`): an
//! `if` group is its condition, those of its `elif` cases and that of
//! `else`, then the entries of `then`, of each case and of `else`; a scope with an `exitIf` starts with its `alive` name.
//! So a set's error at entry N points at the line that wrote it.

use serde_json::Value;

use crate::fields::At;
use crate::source::Src;

pub(crate) fn list(items: &[Value], at: &At, out: &mut Vec<(String, Src)>) {
    for (i, item) in items.iter().enumerate() {
        let at = at.index(i);
        let Some(map) = item.as_object() else {
            out.push((String::new(), at.src()));
            continue;
        };
        if is_group(map) {
            out.push(("if".into(), at.key("if").src()));
            for (i, _, _) in cases(map) {
                out.push(("elif".into(), at.key("elif").index(i).src()));
            }
            if map.contains_key("else") {
                out.push(("else".into(), at.key("else").src()));
            }
            for (inner, at) in branches(map, &at) {
                list(inner, &at, out);
            }
            continue;
        }
        if let Some(scope) = map.get("scope").and_then(Value::as_object) {
            let at = at.key("scope");
            let set = scope.get("set").and_then(Value::as_array);
            if set.is_some_and(|s| exits(s)) {
                out.push(("scope".into(), at.src()));
            }
            list(set.map_or(&[][..], Vec::as_slice), &at.key("set"), out);
            continue;
        }
        if map.contains_key("block") {
            // One written entry, whatever it expands into.
            out.push(("block".into(), at.key("block").src()));
            continue;
        }
        let key = map.keys().next().cloned().unwrap_or_default();
        out.push((key, at.src()));
    }
}

fn is_group(map: &serde_json::Map<String, Value>) -> bool {
    ["then", "elif", "else"]
        .iter()
        .any(|k| map.contains_key(*k))
}

/// The `elif` cases: index, condition, entries.
fn cases(map: &serde_json::Map<String, Value>) -> Vec<(usize, &String, &Vec<Value>)> {
    let cases = map.get("elif").and_then(Value::as_array);
    (cases.into_iter().flatten().enumerate())
        .filter_map(|(i, case)| {
            let (cond, entries) = case.as_object()?.iter().next()?;
            Some((i, cond, entries.as_array()?))
        })
        .collect()
}

/// The entries of `then`, of each `elif` case and of `else`, in order, with
/// where they are written.
fn branches<'v, 'a>(
    map: &'v serde_json::Map<String, Value>,
    at: &At<'a>,
) -> Vec<(&'v [Value], At<'a>)> {
    let mut all = Vec::new();
    if let Some(Value::Array(inner)) = map.get("then") {
        all.push((inner.as_slice(), at.key("then")));
    }
    for (i, cond, entries) in cases(map) {
        all.push((entries.as_slice(), at.key("elif").index(i).key(cond)));
    }
    if let Some(Value::Array(inner)) = map.get("else") {
        all.push((inner.as_slice(), at.key("else")));
    }
    all
}

/// The entries of each branch, in order.
fn bodies(map: &serde_json::Map<String, Value>) -> Vec<&[Value]> {
    let list = |key| map.get(key).and_then(Value::as_array).map(Vec::as_slice);
    (list("then").into_iter())
        .chain(cases(map).into_iter().map(|(_, _, e)| e.as_slice()))
        .chain(list("else"))
        .collect()
}

/// An `exitIf` of this scope (in its groups, not in a scope inside).
fn exits(items: &[Value]) -> bool {
    items.iter().filter_map(Value::as_object).any(|map| {
        map.contains_key("exitIf") || (is_group(map) && bodies(map).into_iter().any(exits))
    })
}

/// A formula of the solution where it is written (`decyra fmt`): file
/// (relative to the solution), 1-based line and column of its key, and the
/// formula.
#[derive(Debug, Clone)]
pub struct FormulaText {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

impl FormulaText {
    /// The formula at `key` (its position is the key's).
    pub(crate) fn at(key: &At, text: &str) -> Self {
        let src = key.src();
        let (file, line, column, _) = src.shown();
        Self {
            file: file.to_owned(),
            line,
            column,
            text: text.to_owned(),
        }
    }
}

/// The formulas of a list-form set (entries, `if`, `stopIf`, `exitIf`, in
/// groups and scopes too) with where they are written.
pub(crate) fn texts(items: &[Value], at: &At, out: &mut Vec<FormulaText>) {
    for (i, item) in items.iter().enumerate() {
        let at = at.index(i);
        let Some(map) = item.as_object() else {
            continue;
        };
        if is_group(map) {
            if let Some(Value::String(cond)) = map.get("if") {
                out.push(FormulaText::at(&at.key("if"), cond));
            }
            // An `elif` condition is a key: `fmt` leaves it as written.
            for (inner, at) in branches(map, &at) {
                texts(inner, &at, out);
            }
        } else if let Some(Value::Array(set)) = map.get("scope").and_then(|s| s.get("set")) {
            texts(set, &at.key("scope").key("set"), out);
        } else if let (1, Some((key, Value::String(text)))) = (map.len(), map.iter().next())
            && key != "each"
            && key != "block"
        {
            out.push(FormulaText::at(&at.key(key), text));
        }
    }
}

/// The bodies of a library file's `functions:`.
pub(crate) fn function_texts(functions: Option<&Value>, at: &At, out: &mut Vec<FormulaText>) {
    for (i, f) in functions
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(Value::String(body)) = f.get("formula") {
            let item = at.key("functions").index(i);
            out.push(FormulaText::at(&item.key("formula"), body));
        }
    }
}
