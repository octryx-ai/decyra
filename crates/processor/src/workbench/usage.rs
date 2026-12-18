//! Where a draft reads or writes a name, for the `/<kind>-changes` calls:
//! the texts of the pipelines that use a file (a node names it, e.g.
//! `schemaRef`; all pipelines without one), that is node configs (keys and
//! values) and `when`, and the scripts and files they name. A name counts
//! where it follows a `.`, stands in quotes, is a map key (`name:`) or a
//! whole config key or value. The nodes that name the file count too: their
//! contributions (e.g. `fields: {events: 1}` of `profile_update`) write it.

use std::collections::BTreeSet;

use decyra_model::Bundle;
use decyra_model::pipeline::Node;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Usage(Vec<Place>);

struct Place {
    pipeline: String,
    node: String,
    kind: &'static str,
    file: Option<String>,
    content: String,
}

impl Usage {
    pub fn index(bundle: &Bundle, file: Option<&str>) -> Self {
        let names_file = |node: &Node| file.is_some_and(|f| strings(&node.config).contains(&f));
        let mut texts = Vec::new();
        for (name, pipeline) in &bundle.pipelines {
            let nodes = &pipeline.spec.nodes;
            if file.is_some() && !nodes.iter().any(names_file) {
                continue;
            }
            for node in nodes {
                texts.extend(node_texts(bundle, name, node, file));
            }
        }
        Self(texts)
    }

    /// `[{pipeline, node, kind, file?}]`: `kind` is `rules` for a rules
    /// node, `script` for a script or file it names, `node` otherwise.
    pub fn find(&self, name: &str) -> Vec<Value> {
        let places: BTreeSet<(&str, &str, &str, Option<&str>)> = (self.0.iter())
            .filter(|t| mentions(&t.content, name))
            .map(|t| {
                (
                    t.pipeline.as_str(),
                    t.node.as_str(),
                    t.kind,
                    t.file.as_deref(),
                )
            })
            .collect();
        places
            .into_iter()
            .map(|(pipeline, node, kind, file)| {
                let mut place = json!({"pipeline": pipeline, "node": node, "kind": kind});
                if let Some(file) = file {
                    place["file"] = json!(file);
                }
                place
            })
            .collect()
    }
}

/// The texts of a node; `checked` (the file being compared) is not one.
fn node_texts(bundle: &Bundle, pipeline: &str, node: &Node, checked: Option<&str>) -> Vec<Place> {
    let own = if node.kind == "rules" {
        "rules"
    } else {
        "node"
    };
    let text = |kind, file: Option<&str>, text: &str| Place {
        pipeline: pipeline.to_owned(),
        node: node.id.clone(),
        kind,
        file: file.map(str::to_owned),
        content: text.to_owned(),
    };
    let values = strings(&node.config);
    let mut texts: Vec<Place> = (values.iter().copied().chain(node.when.as_deref()))
        .map(|value| text(own, None, value))
        .collect();
    let script = (node.config.get("scriptRef").and_then(Value::as_str))
        .and_then(|name| bundle.scripts.get(name))
        .map(|script| script.spec.file.as_str());
    for path in values
        .into_iter()
        .chain(script)
        .filter(|p| Some(*p) != checked)
    {
        if let Some(content) = bundle.file(path) {
            let kind = if own == "rules" { own } else { "script" };
            texts.push(text(kind, Some(path), content));
        }
    }
    texts
}

/// Every text value in a config and every key below the top level (the
/// top-level keys are the node type's own, e.g. `changes`).
pub(crate) fn strings(config: &serde_json::Map<String, Value>) -> Vec<&str> {
    fn walk<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
        match value {
            Value::String(text) => out.push(text),
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            Value::Object(map) => map.iter().for_each(|(key, v)| {
                out.push(key);
                walk(v, out);
            }),
            _ => {}
        }
    }
    let mut out = Vec::new();
    config.values().for_each(|v| walk(v, &mut out));
    out
}

/// `.name`, `"name"`, `'name'`, a map key `name:` (as in `#{name: 1}`, not
/// `name::f`) or the whole text.
fn mentions(text: &str, name: &str) -> bool {
    if text == name {
        return true;
    }
    let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let rest = &text[at + name.len()..];
        let after = rest.chars().next();
        let key = rest.trim_start_matches([' ', '\t']);
        match before {
            Some('.') => !ident(after),
            Some(quote @ ('"' | '\'')) => after == Some(quote),
            _ if !ident(before) => key.starts_with(':') && !key.starts_with("::"),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::mentions;

    #[test]
    fn writes_count_like_reads() {
        for text in [
            "#{tmp: 1}",
            "#{a: 2, tmp : 1}",
            "p.value.tmp",
            "\"tmp\"",
            "tmp",
        ] {
            assert!(mentions(text, "tmp"), "{text}");
        }
        for text in [
            "tmp::f(1)",
            "atmp: 1",
            "tmpx: 1",
            "p.value.tmpx",
            "let tmpx = 1;",
        ] {
            assert!(!mentions(text, "tmp"), "{text}");
        }
    }
}
