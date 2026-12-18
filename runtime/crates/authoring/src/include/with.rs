//! `{include: {file: x.yaml, with: {name: value}}}`: in the included file a
//! text that is exactly `"{with.name}"` becomes the value (a list, a map, a
//! number …); inside a longer text or a key `{with.name}` becomes a scalar's
//! text; a list item that is exactly `"{with.name}"` with a list value is
//! spliced at its place. Only the file itself is filled in: a file it includes gets what
//! it passes on in its own `with`.

use serde_json::{Map, Value};

/// `value` with the `with` names filled in; the names used but not given
/// and those given as a list or map but used inside a text.
pub(super) fn fill(value: &mut Value, given: &Map<String, Value>) -> Vec<String> {
    let mut problems = Vec::new();
    walk(value, given, &mut problems);
    problems.sort();
    problems.dedup();
    problems
}

fn walk(value: &mut Value, given: &Map<String, Value>, problems: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            if let Some(name) = whole(text) {
                match given.get(name) {
                    Some(v) => *value = v.clone(),
                    None => problems.push(format!("with.{name} is not given")),
                }
            } else if text.contains("{with.") {
                *text = inside(text, given, problems);
            }
        }
        Value::Array(items) => {
            // A list item that is exactly `{with.name}` with a list value
            // is spliced at its place (a slot); `[]` leaves nothing.
            let mut out = Vec::with_capacity(items.len());
            for mut item in std::mem::take(items) {
                let slot = item.as_str().and_then(whole).and_then(|n| given.get(n));
                if let Some(Value::Array(list)) = slot {
                    out.extend(list.iter().cloned());
                    continue;
                }
                walk(&mut item, given, problems);
                out.push(item);
            }
            *items = out;
        }
        Value::Object(map) => {
            let entries = std::mem::take(map);
            for (key, mut v) in entries {
                walk(&mut v, given, problems);
                let key = if key.contains("{with.") {
                    inside(&key, given, problems)
                } else {
                    key
                };
                map.insert(key, v);
            }
        }
        _ => {}
    }
}

/// The name of a text that is exactly `{with.name}`.
fn whole(text: &str) -> Option<&str> {
    let name = text.strip_prefix("{with.")?.strip_suffix('}')?;
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        .then_some(name)
}

/// `{with.name}` inside a text replaced by the scalar's text.
fn inside(text: &str, given: &Map<String, Value>, problems: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("{with.") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find('}') else {
            out.push_str(tail);
            return out;
        };
        let name = &tail[6..end];
        match given.get(name) {
            Some(Value::String(s)) => out.push_str(s),
            Some(v @ (Value::Number(_) | Value::Bool(_))) => out.push_str(&v.to_string()),
            Some(_) => problems.push(format!(
                "with.{name} is a list or mapping, used inside a text"
            )),
            None => problems.push(format!("with.{name} is not given")),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::fill;

    #[test]
    fn whole_values_texts_keys_and_problems() {
        let given = json!({"rows": [1, 2], "band": "N3", "n": 4});
        let given = given.as_object().unwrap();
        let mut value = json!({
            "in": "{with.rows}", "{with.band}_score": "x * {with.n}",
            "keep": "{other.name}", "bad": "a {with.rows}", "gone": "{with.missing}"
        });
        let problems = fill(&mut value, given);
        assert_eq!(value["in"], json!([1, 2]));
        assert_eq!(value["N3_score"], "x * 4");
        assert_eq!(value["keep"], "{other.name}", "an each variable stays");
        assert_eq!(
            problems,
            [
                "with.missing is not given",
                "with.rows is a list or mapping, used inside a text"
            ]
        );
    }
}
