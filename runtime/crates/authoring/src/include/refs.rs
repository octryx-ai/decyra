//! `unreferenced-library-file`: a YAML file under `library/` that is no
//! library document is data (a model, a table); one that no document names
//! — no include (those are gone from the tree), no reference `file#…`, no
//! other setting that names the file, also in a document of today's form
//! such as the `data:` lists of a `kind: Script`'s blocks — is likely a
//! leftover or a typo. A file of a shared folder is judged by the project
//! overview only: unreferenced when no server that shares it names it.

use std::collections::BTreeSet;

use decyra_model::{Code, Diagnostic, Position};
use serde_json::{Value, json};

use crate::compile::Parsed;

/// One warning per own data file under `library/` no document names.
pub(crate) fn warnings(parsed: &Parsed) -> Vec<Diagnostic> {
    unnamed(parsed)
        .into_iter()
        .filter(|file| !crate::unused::shared(parsed, file))
        .map(|file| warning(&file))
        .collect()
}

/// The data files of shared folders (as the solution names them) no
/// document of this server names.
fn shared_unnamed(parsed: &Parsed) -> Vec<String> {
    let mut files = unnamed(parsed);
    files.retain(|file| crate::unused::shared(parsed, file));
    files
}

/// The warning of a data file nothing names.
pub(crate) fn warning(file: &str) -> Diagnostic {
    let message = format!(
        "'{file}' is no library document (library, processor_resources, formula_sets, stores, blocks) and nothing includes or references it; name it (`{{include: …}}`, `{file}#…`) or move it out of library/"
    );
    Diagnostic::new(Code::UnreferencedLibraryFile, file, message)
        .located(file, Some(Position { line: 1, column: 1 }))
        .with_params(json!({"file": file}))
}

/// Every data file under `library/` no document names.
fn unnamed(parsed: &Parsed) -> Vec<String> {
    let tree = &parsed.tree;
    if tree.data.is_empty() {
        return Vec::new();
    }
    let mut named = BTreeSet::new();
    let docs = (tree.streams.iter())
        .chain(&tree.library)
        .chain(&tree.server);
    // A `kind: Script`'s blocks read files with their `data:` lists.
    let documents = super::data::documents(tree, &parsed.root);
    for doc in docs {
        texts(&doc.value, &mut named);
    }
    for document in &documents {
        texts(document, &mut named);
    }
    (tree.data.iter())
        .filter(|(rel, file)| !named.iter().any(|n| names(n, rel) || names(n, file)))
        .map(|(_, file)| file.clone())
        .collect()
}

/// The file part (before `#`) of every text in `value`.
fn texts<'v>(value: &'v Value, out: &mut BTreeSet<&'v str>) {
    match value {
        Value::String(text) => {
            out.insert(text.split('#').next().unwrap_or_default());
        }
        Value::Array(items) => items.iter().for_each(|v| texts(v, out)),
        Value::Object(map) => map.values().for_each(|v| texts(v, out)),
        _ => {}
    }
}

/// Whether the written path `named` (maybe with `{variant}`) is `path`.
pub(super) fn names(named: &str, path: &str) -> bool {
    let Some((head, tail)) = named.split_once("{variant}") else {
        return named == path;
    };
    if tail.contains("{variant}") {
        let parts: Vec<&str> = named.split("{variant}").collect();
        let (first, last) = (parts[0], parts[parts.len() - 1]);
        return path.starts_with(first) && path.ends_with(last);
    }
    path.len() > head.len() + tail.len() && path.starts_with(head) && path.ends_with(tail)
}

/// What the project overview needs of a server: its shared folders and
/// their data files it does not name (as the server names them).
pub(crate) struct SharedFiles {
    folders: Vec<String>,
    unnamed: Vec<String>,
}

/// The [`SharedFiles`] of the server at `root`.
pub(crate) fn shared_files(root: &std::path::Path) -> Result<SharedFiles, Vec<Diagnostic>> {
    let parsed = crate::compile::parse(root, &mut Vec::new())?;
    let folders = (parsed.server.iter().flat_map(|s| &s.shared))
        .map(|(dir, _)| dir.clone())
        .collect();
    Ok(SharedFiles {
        folders,
        unnamed: shared_unnamed(&parsed),
    })
}

/// The project's `unreferenced-library-file` warnings of shared folders:
/// a file no server sharing its folder names. `servers`: (folder of the
/// server in the project, its [`SharedFiles`]).
pub(crate) fn project(servers: &[(String, SharedFiles)]) -> Vec<Diagnostic> {
    let at = |server: &str, path: &str| super::normal(&format!("{server}/{path}"));
    let mut sharing: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut unnamed: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (server, files) in servers {
        for folder in files.folders.iter().filter_map(|f| at(server, f)) {
            *sharing.entry(folder).or_default() += 1;
        }
        for file in files.unnamed.iter().filter_map(|f| at(server, f)) {
            *unnamed.entry(file).or_default() += 1;
        }
    }
    (unnamed.into_iter())
        .filter(|(file, n)| {
            (sharing.iter()).any(|(dir, all)| {
                file.strip_prefix(dir.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
                    && n == all
            })
        })
        .map(|(file, _)| warning(&file))
        .collect()
}
