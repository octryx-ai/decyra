//! The steps a `formula` step reads. In the formula language a path that
//! does not start with `event`, `meta` or `nodes` names a node (`score.value`
//! is `nodes.score.value`), so the formula text names earlier steps without
//! `${…}`; each one is a dependency of the step. The text itself is left as
//! it is: the formula module reads both forms. A name in the step's `bind`
//! (`{request_in: card_in}`) is read as the step it is bound to.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// The block whose argument of the same name is a formula.
pub(crate) const FORMULA: &str = "formula";
/// Its argument holding a formula set: every text in it is a formula (or
/// a name, which reads nothing it does not also name in a formula).
pub(crate) const SET: &str = "set";
/// Its argument naming steps the formulas read under another name.
const BIND: &str = "bind";

/// The earlier steps the formulas of a `formula` step's arguments read,
/// through its `bind`.
pub(crate) fn reads(
    args: &Map<String, Value>,
    known: &dyn Fn(&str) -> bool,
    used: &mut BTreeSet<String>,
) {
    let bind = args.get(BIND).and_then(Value::as_object);
    let bound = |name: &str| bind.and_then(|b| b.get(name)).and_then(Value::as_str);
    let known_bound = |name: &str| bound(name).map_or_else(|| known(name), known);
    let mut found = BTreeSet::new();
    for key in [FORMULA, SET] {
        if let Some(value) = args.get(key) {
            scan(value, &known_bound, &mut found);
        }
    }
    used.extend(found.iter().map(|n| bound(n).unwrap_or(n).to_owned()));
}

/// The earlier steps the formulas in `value` read (texts at any depth).
pub(crate) fn scan(
    value: &serde_json::Value,
    known: &dyn Fn(&str) -> bool,
    used: &mut BTreeSet<String>,
) {
    match value {
        serde_json::Value::String(text) => used.extend(names(text, known)),
        serde_json::Value::Array(items) => items.iter().for_each(|v| scan(v, known, used)),
        serde_json::Value::Object(map) => map.values().for_each(|v| scan(v, known, used)),
        _ => {}
    }
}

/// Earlier steps (`known`) the formula reads: path roots outside text in
/// double quotes (`""` is a quote inside), not function names (followed by
/// `(`), and `nodes.<name>`.
pub fn names(text: &str, known: &dyn Fn(&str) -> bool) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut used = BTreeSet::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            i = after_text(&chars, i);
        } else if c.is_ascii_digit() {
            i = after_word(&chars, i);
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = after_word(&chars, i);
            let root = i == 0 || chars[i - 1] != '.';
            let word: String = chars[i..end].iter().collect();
            if root && !is_call(&chars, end) {
                if word == "nodes" && chars.get(end) == Some(&'.') {
                    let next = after_word(&chars, end + 1);
                    let name: String = chars[end + 1..next].iter().collect();
                    if known(&name) {
                        used.insert(name);
                    }
                } else if known(&word) {
                    used.insert(word);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    used
}

/// The index after a word (letters, digits, `_`), or after a number with
/// its exponent.
fn after_word(chars: &[char], start: usize) -> usize {
    let mut end = start;
    while chars
        .get(end)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
    {
        end += 1;
    }
    end
}

/// The index after text in double quotes starting at `start`.
fn after_text(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        if chars[i] == '"' {
            if chars.get(i + 1) == Some(&'"') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    i
}

/// True when the word ending at `end` is a function call: `(` follows.
fn is_call(chars: &[char], end: usize) -> bool {
    chars[end..]
        .iter()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| *c == '(')
}
