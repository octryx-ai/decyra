//! Includes over the whole folder: every stream and library document is
//! expanded; an included file is part of its includer only (neither parsed
//! on its own nor copied), and a YAML file under `library/` that is no
//! library document is data, copied into the bundle as written.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::Value;

use super::{expand, normal};
use crate::fields::Problems;
use crate::shared::Root;
use crate::source::{Doc, Tree};

/// Expands the includes of `tree`; `shared` are the shared folders as
/// `server.yaml` writes them.
pub(crate) fn apply(tree: &mut Tree, root: &Root, shared: &[String], p: &mut Problems) {
    let prefixes: Vec<String> = (shared.iter())
        .filter_map(|dir| normal(dir))
        .map(|dir| format!("{dir}/"))
        .collect();
    let mut included = BTreeSet::new();
    let mut found = Vec::new();
    // A data file ships as written: its text is not expanded.
    let library = tree.library.iter_mut().filter(|doc| is_library(doc));
    for doc in tree.streams.iter_mut().chain(library) {
        let mut own = Vec::new();
        included.extend(expand(doc, &root.dir, &prefixes, &mut own));
        found.push((normal(&doc.file), own));
    }
    // An included file counts only within its includer; a file several
    // documents include reports its own problems once.
    let mut seen = Vec::new();
    for (name, own) in found {
        if name.is_some_and(|n| included.contains(&n)) {
            continue;
        }
        for problem in own {
            if !seen.contains(&problem) {
                seen.push(problem.clone());
                p.push(problem);
            }
        }
    }
    if included.is_empty() {
        finish(tree, root, shared, &prefixes, p);
        return;
    }
    let disk: BTreeSet<PathBuf> = (included.iter())
        .filter_map(|name| root.dir.join(name).canonicalize().ok())
        .collect();
    let gone = |doc: &Doc| normal(&doc.file).is_some_and(|n| included.contains(&n));
    tree.streams.retain(|doc| !gone(doc));
    tree.library.retain(|doc| !gone(doc));
    let origins = &tree.origins;
    tree.others.retain(|f| {
        let at = origins.get(f).cloned().unwrap_or_else(|| root.dir.join(f));
        at.canonicalize().map_or(true, |at| !disk.contains(&at))
    });
    finish(tree, root, shared, &prefixes, p);
}

/// Relative references in library documents, data files apart, and the
/// includes of the data files references name.
fn finish(tree: &mut Tree, root: &Root, shared: &[String], prefixes: &[String], p: &mut Problems) {
    for doc in tree.library.iter_mut().filter(|doc| is_library(doc)) {
        super::relative::rewrite(doc, prefixes, p);
    }
    data(tree, root, shared);
    super::tests::apply(tree, root, prefixes, p);
    super::data::apply(tree, root, prefixes, p);
}

/// Library files that hold no library section (and no `cases:`) are data:
/// they join the files copied as written (a model or table a step names).
fn data(tree: &mut Tree, root: &Root, shared: &[String]) {
    let (keep, data): (Vec<Doc>, Vec<Doc>) = std::mem::take(&mut tree.library)
        .into_iter()
        .partition(is_library);
    tree.library = keep;
    for doc in data {
        let prefix = (shared.iter())
            .map(|dir| format!("{dir}/"))
            .find(|prefix| doc.file.starts_with(prefix.as_str()));
        let rel = prefix
            .as_ref()
            .map_or(doc.file.as_str(), |p| &doc.file[p.len()..]);
        if prefix.is_some() {
            tree.origins
                .insert(rel.to_owned(), root.dir.join(&doc.file));
        }
        tree.data.push((rel.to_owned(), doc.file.clone()));
        if !tree.others.iter().any(|f| f == rel) {
            tree.others.push(rel.to_owned());
        }
    }
}

fn is_library(doc: &Doc) -> bool {
    let Value::Object(root) = &doc.value else {
        return false;
    };
    root.contains_key("cases")
        || crate::library::SECTIONS
            .iter()
            .any(|k| root.contains_key(*k))
}
