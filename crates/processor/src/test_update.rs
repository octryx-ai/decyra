//! `decyra test --update`: the actual values of failing saved cases written
//! into the cases as their new expected values, in the authoring files, so
//! a deliberate change of results is one reviewed diff. Only values a case
//! already expects are replaced (a leaf of `expect`: `values.<step>.<key>`,
//! `response.body.<key>` …), each on one line as JSON (valid YAML); keys are
//! found by indentation below the case's line. What cannot be placed so
//! (flow mappings, a key the file does not write) is listed, not guessed.

use std::collections::BTreeMap;
use std::path::Path;

use decyra_model::testsuite::Expect;
use serde_json::Value;

/// Every expected leaf the simulation did not deliver, with what it gave:
/// (path below `expect`, actual value).
pub(crate) fn leaves(expect: &Expect, sim: &Value) -> Vec<(Vec<String>, Value)> {
    let mut out = Vec::new();
    if let Some(want) = &expect.response {
        walk(want, &sim["response"], vec!["response".into()], &mut out);
    }
    for (label, map) in [("values", &expect.values), ("nodes", &expect.nodes)] {
        for (name, want) in map {
            walk(
                want,
                &sim["nodes"][name.as_str()],
                vec![label.into(), name.clone()],
                &mut out,
            );
        }
    }
    out
}

fn walk(want: &Value, got: &Value, path: Vec<String>, out: &mut Vec<(Vec<String>, Value)>) {
    match (want, got) {
        (Value::Object(w), Value::Object(g)) => {
            for (key, value) in w {
                let mut at = path.clone();
                at.push(key.clone());
                walk(value, g.get(key).unwrap_or(&Value::Null), at, out);
            }
        }
        (w, g) if w == g => {}
        (_, g) => out.push((path, g.clone())),
    }
}

/// What one update did: values written per file, values it could not place.
#[derive(Default)]
pub struct Updated {
    pub written: BTreeMap<String, usize>,
    pub missed: Vec<String>,
}

/// Writes `updates` (path below `expect`, value) of the case whose item
/// starts at `line` (1-based) of `file` under `root`.
pub(crate) fn write(
    root: &Path,
    file: &str,
    line: usize,
    updates: &[(Vec<String>, Value)],
    done: &mut Updated,
) -> std::io::Result<()> {
    let path = root.join(file);
    let mut text = std::fs::read_to_string(&path)?;
    for (at, value) in updates {
        let mut keys = vec!["expect".to_owned()];
        keys.extend(at.iter().cloned());
        match set_expected(&text, line, &keys, value) {
            Some(new) => {
                text = new;
                *done.written.entry(file.to_owned()).or_default() += 1;
            }
            None => done
                .missed
                .push(format!("{file}:{line}: expect.{}", at.join("."))),
        }
    }
    std::fs::write(&path, text)
}

/// `text` with the value at `keys` below the case item at `line` replaced;
/// `None` when it is not written so (flow mapping, key missing).
pub fn set_expected(text: &str, line: usize, keys: &[String], value: &Value) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let item = lines.get(line.checked_sub(1)?)?;
    let dash = indent(item);
    // The case's keys sit at the column after "- ".
    let mut parent = dash;
    let (mut from, mut to) = (line - 1, block_end(&lines, line - 1, dash));
    let mut first = true;
    let mut found = None;
    for key in keys {
        let (at, col) = find_key(&lines, from, to, parent, key, first)?;
        first = false;
        found = Some((at, col));
        parent = col;
        from = at;
        to = block_end(&lines, at, col);
    }
    let (at, col) = found?;
    let head = &lines[at][..col];
    let key_text = key_part(lines[at].get(col..)?)?;
    let replaced = format!("{head}{key_text}: {}", flow(value));
    let mut out: Vec<String> = lines[..at].iter().map(|l| (*l).to_owned()).collect();
    out.push(replaced);
    out.extend(
        lines[block_end(&lines, at, col)..]
            .iter()
            .map(|l| (*l).to_owned()),
    );
    Some(out.join("\n"))
}

/// A value on one line, JSON with ", " between items (valid YAML).
fn flow(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(flow).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => {
            let fields: Vec<String> = (map.iter())
                .map(|(k, v)| format!("{}: {}", Value::from(k.as_str()), flow(v)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        other => other.to_string(),
    }
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The first line after `at` that is not inside its block (lines indented
/// more than `col`; blank lines only between them).
fn block_end(lines: &[&str], at: usize, col: usize) -> usize {
    let (mut end, mut last) = (at + 1, at + 1);
    while end < lines.len() {
        let l = lines[end];
        if !l.trim().is_empty() {
            if indent(l) <= col {
                break;
            }
            last = end + 1;
        }
        end += 1;
    }
    last
}

/// The line and column of `key` among the direct children of the block
/// `from..to` (children are the lines indented the least beyond `parent`;
/// for the case item itself, its "- " line counts too).
fn find_key(
    lines: &[&str],
    from: usize,
    to: usize,
    parent: usize,
    key: &str,
    item: bool,
) -> Option<(usize, usize)> {
    let mut child = None;
    for (i, l) in lines.iter().enumerate().take(to).skip(from) {
        let t = l.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let (col, rest) = if item && i == from {
            let after = t.strip_prefix("- ")?;
            (
                indent(l) + 2 + (after.len() - after.trim_start().len()),
                after.trim_start(),
            )
        } else if i == from {
            continue;
        } else {
            (indent(l), t)
        };
        if col <= parent && !(item && i == from) {
            continue;
        }
        let want = *child.get_or_insert(col);
        if col == want && key_part(rest).is_some_and(|k| unquote(k) == key) {
            return Some((i, col));
        }
    }
    None
}

/// The key of `key: …` (plain or quoted), when the line is one.
fn key_part(rest: &str) -> Option<&str> {
    let end = if rest.starts_with('"') || rest.starts_with('\'') {
        let q = rest.chars().next()?;
        rest[1..].find(q)? + 2
    } else {
        rest.find(':')?
    };
    rest[end..].starts_with(':').then(|| &rest[..end])
}

fn unquote(key: &str) -> &str {
    key.trim_matches(|c| c == '"' || c == '\'')
}
