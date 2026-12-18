//! The bundle of one role (`compile(root, Some(role))`): only the role's
//! streams and what they use. Resource tests run only for the resources
//! its streams (or the library's blocks) call; a store stays when a
//! compiled document, a copied YAML document, a script or another entry
//! of `server.yaml` names it; a copied file of test suites goes when its
//! suites run streams of other roles only.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::compile::Parsed;
use crate::emit::Writer;
use crate::out_stream::Scripts;
use crate::procs::{Kind, Proc};

/// The keys of the resources the selected streams and the library's
/// blocks call, also through other resources.
pub(crate) fn resources(parsed: &Parsed, selected: &BTreeSet<String>) -> BTreeSet<String> {
    used(parsed, selected).resources
}

/// What the selected streams and the library's blocks use of the library.
#[derive(Default)]
pub(crate) struct Used {
    /// Resource keys (`label@version`).
    pub resources: BTreeSet<String>,
    /// Formula set names.
    pub sets: BTreeSet<String>,
}

/// The resources and formula sets the selected streams and the library's
/// blocks call, also through other resources.
pub(crate) fn used(parsed: &Parsed, selected: &BTreeSet<String>) -> Used {
    let mut found = Used::default();
    for stream in parsed.streams.iter().filter(|s| selected.contains(&s.name)) {
        walk(parsed, &stream.procs, &mut found);
        walk(parsed, &stream.after, &mut found);
    }
    for block in &parsed.library.blocks {
        let called = block
            .value
            .pointer("/implementation/resource")
            .and_then(Value::as_str);
        let resource = called.and_then(|r| r.split_once('@'));
        let resource = resource.and_then(|(l, v)| parsed.library.find(l, Some(v)).ok());
        if let Some(resource) = resource
            && found.resources.insert(resource.key())
        {
            walk(parsed, &resource.procs, &mut found);
        }
    }
    found
}

fn walk(parsed: &Parsed, procs: &[Proc], found: &mut Used) {
    for proc in procs {
        match &proc.kind {
            Kind::Resource { label, version } => {
                let Ok(resource) = parsed.library.find(label, version.as_deref()) else {
                    continue;
                };
                if found.resources.insert(resource.key()) {
                    walk(parsed, &resource.procs, found);
                }
            }
            Kind::FormulaSet { set, .. } => {
                found.sets.insert(set.clone());
            }
            Kind::Branch(lanes) => lanes.iter().for_each(|lane| walk(parsed, lane, found)),
            Kind::If {
                then, otherwise, ..
            } => {
                walk(parsed, then, found);
                walk(parsed, otherwise, found);
            }
            Kind::Switch(cases) => cases.iter().for_each(|c| walk(parsed, &c.procs, found)),
            Kind::Script { .. } | Kind::Block { .. } => {}
        }
    }
}

/// The stores something of the role's bundle names.
pub(crate) fn stores(
    parsed: &Parsed,
    copies: &[String],
    w: &Writer,
    scripts: &Scripts,
) -> BTreeSet<String> {
    let Some(server) = &parsed.server else {
        return BTreeSet::new();
    };
    let mut texts: Vec<String> = w.texts().map(str::to_owned).collect();
    let files = (copies.iter().filter(|f| crate::source::is_yaml(f)))
        .chain(scripts.values().map(|(path, _)| path));
    texts.extend(files.filter_map(|f| std::fs::read_to_string(parsed.root.join(f)).ok()));
    let entries = (server.lists.iter().chain(&server.metrics))
        .chain(&server.plugins)
        .map(|n| (n.name.as_str(), n.value.to_string()));
    let others: Vec<(&str, String)> = entries
        .chain(
            server
                .stores
                .iter()
                .map(|n| (n.name.as_str(), n.value.to_string())),
        )
        .collect();
    (server.stores.iter())
        .map(|store| store.name.as_str())
        .filter(|name| {
            texts.iter().any(|t| names(t, name))
                || others
                    .iter()
                    .any(|(owner, t)| owner != name && names(t, name))
        })
        .map(str::to_owned)
        .collect()
}

/// True when `name` stands in `text` as a word of its own.
fn names(text: &str, name: &str) -> bool {
    let part =
        |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    text.match_indices(name).any(|(at, _)| {
        !part(text[..at].chars().next_back()) && !part(text[at + name.len()..].chars().next())
    })
}

/// Whether a copied file stays: anything but test suites that run only
/// streams the role does not have.
pub(crate) fn keeps(parsed: &Parsed, file: &str, selected: &BTreeSet<String>) -> bool {
    if !crate::source::is_yaml(file) {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(parsed.root.join(file)) else {
        return true;
    };
    let Some(docs) = crate::source::documents(&text) else {
        return true;
    };
    keeps_suites(parsed, &docs, selected)
}

/// Whether documents `docs` stay: anything but test suites that run
/// only streams the role does not have.
pub(crate) fn keeps_suites(parsed: &Parsed, docs: &[Value], selected: &BTreeSet<String>) -> bool {
    let suites = docs
        .iter()
        .all(|d| d.get("kind").and_then(Value::as_str) == Some("TestSuite"));
    let mut runs = BTreeSet::new();
    for doc in docs {
        runs.extend(doc.pointer("/spec/pipeline").and_then(Value::as_str));
        let cases = doc
            .pointer("/spec/cases")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        runs.extend(cases.filter_map(|c| c.get("entrypoint").and_then(Value::as_str)));
    }
    let other =
        |name: &&str| !selected.contains(*name) && parsed.streams.iter().any(|s| s.name == *name);
    !(suites && !docs.is_empty() && runs.iter().any(other))
}
