//! Includes in data files: a YAML file a table reference names
//! (`models/u20.yaml#`, `#/pointer`), a `data` step or a script block's
//! `data:` list reads (`file: io.yaml`) may split itself with `include` as a
//! library document does (paths relative to it, the same forms and
//! checks). It is expanded here, so the bundle ships one file whose value
//! is that of the unsplit file; the included files belong to it alone.
//! The formula libraries `formulas/*.yaml` are expanded the same way.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use super::refs::names;
use super::{expand, has_include, normal};
use crate::fields::Problems;
use crate::shared::Root;
use crate::source::{Tree, is_yaml};

/// Expands the data files of `tree` that a reference names and that
/// include others; `prefixes` are the shared folders (normalised, `/`).
pub(super) fn apply(tree: &mut Tree, root: &Root, prefixes: &[String], p: &mut Problems) {
    let named = named(tree, root);
    // A file of a shared folder is read where it lies (`../../common/…`).
    let others = (tree.others.iter()).filter(|f| is_yaml(f)).map(|f| {
        let at = (tree.origins.get(f))
            .and_then(|o| o.strip_prefix(&root.dir).ok())
            .map(|o| o.to_string_lossy().into_owned());
        (f.clone(), at.unwrap_or_else(|| f.clone()))
    });
    let candidates: Vec<(String, String)> = (tree.data.iter().cloned())
        .chain(others)
        .filter(|(rel, file)| {
            rel.starts_with("formulas/") || named.iter().any(|n| names(n, rel) || names(n, file))
        })
        .collect();
    let mut included = BTreeSet::new();
    for (rel, file) in candidates {
        if let Some(json) = expanded(&root.dir, &file, prefixes, &mut included, p) {
            tree.expanded.insert(rel, json);
        }
    }
    let gone = |file: &str| {
        let name = normal(file).unwrap_or_default();
        included.contains(&name) && !named.iter().any(|n| names(n, file))
    };
    let mut dropped = BTreeSet::new();
    tree.data.retain(|(rel, file)| {
        let keep = !gone(file);
        if !keep {
            dropped.insert(rel.clone());
        }
        keep
    });
    let (expanded, origins) = (&tree.expanded, &tree.origins);
    tree.others.retain(|f| {
        let own_gone = gone(f) && !origins.contains_key(f);
        !(expanded.contains_key(f) || dropped.contains(f) || own_gone)
    });
}

/// The value of data file `file` (below the solution folder `dir`) as
/// JSON with its includes expanded; `None` when it includes nothing (it
/// ships as written).
fn expanded(
    dir: &Path,
    file: &str,
    prefixes: &[String],
    included: &mut BTreeSet<String>,
    p: &mut Problems,
) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(file)).ok()?;
    if !text.contains("include") {
        return None;
    }
    let mut doc = crate::source::parse(file, &text, p)?;
    if !has_include(&doc.value) {
        return None;
    }
    included.extend(expand(&mut doc, dir, prefixes, p));
    let json = serde_json::to_string(&doc.value).unwrap_or_default();
    Some(format!("{json}\n"))
}

/// Every YAML file the documents of the solution name.
fn named(tree: &Tree, root: &Root) -> BTreeSet<String> {
    let mut named = BTreeSet::new();
    let docs = (tree.streams.iter())
        .chain(&tree.library)
        .chain(&tree.server);
    for doc in docs {
        references(&doc.value, &mut named);
    }
    for document in documents(tree, root) {
        references(&document, &mut named);
    }
    named
}

/// The documents of today's form among the copied YAML files (a `kind:
/// Script` with its blocks' `data:`, a pipeline's `data` steps).
pub(super) fn documents(tree: &Tree, root: &Root) -> Vec<Value> {
    let yaml = (tree.others.iter()).filter(|f| is_yaml(f) && !f.starts_with("formulas/"));
    let texts = yaml.filter_map(|f| {
        let at = tree
            .origins
            .get(f)
            .cloned()
            .unwrap_or_else(|| root.dir.join(f));
        std::fs::read_to_string(at).ok()
    });
    (texts.filter(|t| t.contains("kind:") || t.contains("apiVersion:")))
        .filter_map(|text| crate::source::documents(&text))
        .flatten()
        .filter(|doc| doc.get("apiVersion").is_some() || doc.get("kind").is_some())
        .collect()
}

/// Every YAML file `value` names: the file part of a table reference
/// (`file#…`) or a whole text (`file: x.yaml` of a `data` step or of a
/// script block's `data:` list).
fn references(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => {
            let file = text.split_once('#').map_or(text.as_str(), |(file, _)| file);
            if is_yaml(file) {
                out.insert(file.to_owned());
            }
        }
        Value::Array(items) => items.iter().for_each(|v| references(v, out)),
        Value::Object(map) => map.values().for_each(|v| references(v, out)),
        _ => {}
    }
}
