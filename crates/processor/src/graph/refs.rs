//! What a step reads, field by field: `step.field` paths in formulas and in
//! conditions, `${step.field}` in templates, `nodes.step.field` in scripts.
//! A path without a field reads the whole value; `nodes[…]` in a script is a
//! read the text does not name.

/// One reference: the step (or `event`) and the field after it, if any.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ref {
    pub step: String,
    pub field: Option<String>,
}

/// References in a formula or condition: path roots outside quoted text
/// that `known` names, not function names; `nodes.x` is `x`.
pub(crate) fn expression(text: &str, known: &dyn Fn(&str) -> bool, out: &mut Vec<Ref>) {
    scan(text, known, false, out);
}

/// References in the `${…}` parts of a template text (`${setting:…}` and
/// `${secret:…}` read none).
pub(crate) fn template(text: &str, known: &dyn Fn(&str) -> bool, out: &mut Vec<Ref>) {
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let inner = &rest[at + 2..];
        let end = closing(inner).unwrap_or(inner.len());
        let part = &inner[..end];
        let word_end = part.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
        if word_end.is_none_or(|i| part.as_bytes()[i] != b':') {
            scan(part, known, false, out);
        }
        rest = &inner[end.min(inner.len())..];
    }
}

/// References in a script: only `nodes.x[.f]` and `event.f` (other names
/// are the script's own); true when it reads `nodes[…]`, which no text names.
pub(crate) fn script(text: &str, known: &dyn Fn(&str) -> bool, out: &mut Vec<Ref>) -> bool {
    scan(text, known, true, out)
}

/// Index of the `}` that closes a `${`, nested braces and quotes skipped.
fn closing(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut depth, mut i) = (0usize, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'"' => i = after_quote(bytes, i),
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(i),
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Index of the closing quote of the text starting at `i` (`""` and `\"`
/// stay inside).
fn after_quote(bytes: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < bytes.len() {
        match (bytes[i], bytes.get(i + 1)) {
            (b'\\', _) | (b'"', Some(b'"')) => i += 2,
            (b'"', _) => return i,
            _ => i += 1,
        }
    }
    i
}

fn word_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

/// The word at `i` when `bytes[i]` is `.` followed by a name.
fn member(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let start = i + 1;
    (bytes.get(i) == Some(&b'.')
        && bytes
            .get(start)
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_'))
    .then(|| (start, word_end(bytes, start)))
}

fn scan(text: &str, known: &dyn Fn(&str) -> bool, only_nodes: bool, out: &mut Vec<Ref>) -> bool {
    let bytes = text.as_bytes();
    let mut dynamic = false;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' {
            i = after_quote(bytes, i) + 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let end = word_end(bytes, i);
            let root = i == 0 || bytes[i - 1] != b'.';
            i = if root && bytes.get(end) != Some(&b'(') {
                path(text, (i, end), known, only_nodes, out, &mut dynamic)
            } else {
                end
            };
        } else {
            i += 1;
        }
    }
    dynamic
}

/// The path whose root is the word at `start..end`: a reference when it
/// names a step (`nodes.x`, `event`, or a known name outside scripts);
/// where scanning goes on.
fn path(
    text: &str,
    (start, end): (usize, usize),
    known: &dyn Fn(&str) -> bool,
    only_nodes: bool,
    out: &mut Vec<Ref>,
    dynamic: &mut bool,
) -> usize {
    let bytes = text.as_bytes();
    let word = |(a, b): (usize, usize)| text[a..b].to_owned();
    let name = &text[start..end];
    if name == "nodes" {
        *dynamic |= bytes.get(end) == Some(&b'[');
        if let Some(step) = member(bytes, end).filter(|(a, b)| known(&text[*a..*b])) {
            out.push(Ref {
                step: word(step),
                field: member(bytes, step.1).map(word),
            });
            return step.1;
        }
    } else if name == "event" || (!only_nodes && known(name)) {
        out.push(Ref {
            step: name.to_owned(),
            field: member(bytes, end).map(word),
        });
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(name: &str) -> bool {
        matches!(name, "event" | "rec" | "score" | "tenant")
    }

    type Scan = fn(&str, &dyn Fn(&str) -> bool, &mut Vec<Ref>);

    fn refs(f: Scan, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        f(text, &known, &mut out);
        (out.iter())
            .map(|r| {
                format!(
                    "{}{}",
                    r.step,
                    r.field
                        .as_deref()
                        .map_or_else(String::new, |f| format!(".{f}"))
                )
            })
            .collect()
    }

    #[test]
    fn formulas_name_steps_by_their_paths() {
        let text = r#"IF(ISBLANK(rec.A), score.value, "rec.B") & GET(rec, "C") & nodes.tenant.id & other.x"#;
        assert_eq!(
            refs(expression, text),
            ["rec.A", "score.value", "rec", "tenant.id"]
        );
        assert_eq!(
            refs(expression, r#"event.IDVAR_X = "a""b" & rec.Y"#),
            ["event.IDVAR_X", "rec.Y"]
        );
    }

    #[test]
    fn templates_read_inside_their_parts() {
        let text = "${rec.A}-${setting:host}-${secret:key}-${score}";
        assert_eq!(refs(template, text), ["rec.A", "score"]);
    }

    #[test]
    fn scripts_read_through_nodes_only() {
        let mut out = Vec::new();
        let dynamic = script(
            "let rec = 1; nodes.score.v + nodes[name] + event.x",
            &known,
            &mut out,
        );
        assert!(dynamic);
        assert_eq!(
            out,
            [
                Ref {
                    step: "score".into(),
                    field: Some("v".into())
                },
                Ref {
                    step: "event".into(),
                    field: Some("x".into())
                },
            ]
        );
    }
}
