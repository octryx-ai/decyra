//! Which message fields a processor reads: names in its value references
//! (`country.code`), in `${…}` templates and conditions, and `nodes.<name>`
//! in its script. The result is a set of candidates; callers keep those
//! that are fields of the stream.

use std::collections::BTreeSet;

use serde_json::Value;

/// Settings that name things other than fields read: the step itself, its
/// order, and the sources, files and models it uses.
const NOT_READ: [&str; 14] = [
    "name",
    "bindOptional",
    "part",
    "after",
    "authoredAt",
    "datasourceRef",
    "source",
    "file",
    "files",
    "dir",
    "model",
    "packages",
    "rules",
    "lists",
];

/// Candidate field names a step of block `base` (without version) reads:
/// its settings, or for a `map` step its sources and templates.
pub(crate) fn of_step(base: &str, settings: &Value, out: &mut BTreeSet<String>) {
    if base == crate::map_step::MAP {
        crate::map_step::reads(settings, out);
    } else {
        of_settings(settings, out);
    }
}

/// Candidate field names in a step's settings; a formula step's `bind`
/// (`{read: instead}`) renames what its formulas read.
pub(crate) fn of_settings(settings: &Value, out: &mut BTreeSet<String>) {
    // A short form (`data: <name>`) names an entry of server.yaml: no field.
    let Value::Object(map) = settings else {
        return;
    };
    let bind = map.get("bind").and_then(Value::as_object);
    for (key, value) in map.iter().filter(|(k, _)| !NOT_READ.contains(&k.as_str())) {
        match bind {
            Some(bind) if matches!(key.as_str(), "formula" | "set") => {
                let mut found = BTreeSet::new();
                of_value(value, &mut found);
                let bound = |n: String| {
                    bind.get(&n)
                        .and_then(Value::as_str)
                        .map_or(n, str::to_owned)
                };
                out.extend(found.into_iter().map(bound));
            }
            _ => of_value(value, out),
        }
    }
}

/// Candidate field names in a value.
pub(crate) fn of_value(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(text) if text.contains("${") => {
            let mut rest = text.as_str();
            while let Some(start) = rest.find("${") {
                let inner = &rest[start + 2..];
                let end = inner.find('}').unwrap_or(inner.len());
                of_expression(&inner[..end], out);
                rest = &inner[end..];
            }
        }
        Value::String(text) => {
            if let Some((root, _)) = decyra_model::steps::split_reference(text) {
                out.insert(root.to_owned());
            }
        }
        Value::Array(items) => items.iter().for_each(|v| of_value(v, out)),
        Value::Object(map) => map.values().for_each(|v| of_value(v, out)),
        _ => {}
    }
}

/// Root names of an expression: words outside quotes that do not follow a
/// `.` and are not function calls; `nodes.<name>` counts as `<name>`.
pub(crate) fn of_expression(text: &str, out: &mut BTreeSet<String>) {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' || c == '`' {
            i += 1;
            while i < chars.len() && chars[i] != c {
                i += 1;
            }
            i += 1;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = word_end(&chars, i);
            let after_dot = i > 0 && chars[i - 1] == '.';
            let call = chars.get(end) == Some(&'(');
            if !after_dot && !call {
                let word: String = chars[i..end].iter().collect();
                if word == "nodes" && chars.get(end) == Some(&'.') {
                    let next = word_end(&chars, end + 1);
                    out.insert(chars[end + 1..next].iter().collect());
                } else {
                    out.insert(word);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
}

/// `nodes.<name>` and `nodes["<name>"]` in a script, and `event`/`meta`.
pub(crate) fn of_script(text: &str, out: &mut BTreeSet<String>) {
    for root in decyra_model::steps::ROOTS {
        if text.contains(&format!("{root}.")) || text.contains(&format!("{root}[")) {
            out.insert(root.to_owned());
        }
    }
    for (at, _) in text.match_indices("nodes") {
        let rest = &text[at + "nodes".len()..];
        let name = if let Some(dotted) = rest.strip_prefix('.') {
            dotted
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
        } else if let Some(quoted) = rest.strip_prefix("[\"") {
            quoted.split('"').next()
        } else {
            None
        };
        let before = text[..at].chars().next_back();
        let separate = before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'));
        if let Some(name) = name.filter(|n| !n.is_empty() && separate) {
            out.insert(name.to_owned());
        }
    }
}

fn word_end(chars: &[char], start: usize) -> usize {
    let mut end = start;
    while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
        end += 1;
    }
    end
}
