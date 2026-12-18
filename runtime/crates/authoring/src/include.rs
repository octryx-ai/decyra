//! `{include: <file>}` in stream and library documents: a value written
//! as `{include: x.yaml}` is the content of that file; a list item of that
//! form splices the list the file holds; next to other keys of a mapping,
//! the mapping the file holds joins them. Paths are relative to the
//! including file and stay inside the solution and its shared folders.
//! Values keep where they are written: a problem in included content names
//! the included file and the `include` it came from (`Links`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use decyra_model::Position;
use decyra_model::gate::SourceMap;
use serde_json::Value;

use crate::fields::Problems;
use crate::source::{Doc, Src, Within};

/// For a document with included content: the included files and, by path
/// in the expanded value, where that value is written.
pub(crate) struct Links {
    parts: Vec<Part>,
    links: BTreeMap<String, Origin>,
}

/// One included file.
struct Part {
    file: String,
    map: SourceMap,
}

/// Where a value of the expanded document is written: a path of the
/// document itself (`part: None`, a list item moved by a splice) or of an
/// included file.
#[derive(Clone, Default)]
struct Origin {
    part: Option<usize>,
    path: String,
    /// The outermost `include` in the document.
    outer: Option<Position>,
    /// `<file>:<line>` of the `include` that brought the part in.
    from: String,
}

impl Origin {
    fn key(&self, key: &str) -> Self {
        let path = if self.path.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.path)
        };
        Self {
            path,
            ..self.clone()
        }
    }

    fn index(&self, i: usize) -> Self {
        let path = format!("{}[{i}]", self.path);
        Self {
            path,
            ..self.clone()
        }
    }
}

impl Links {
    /// Where `path` of the expanded `doc` is written, when it is a value
    /// an include moved or brought in.
    pub fn src(&self, doc: &Doc, path: &str) -> Option<Src> {
        let mut cut = path.len();
        let origin = loop {
            if let Some(found) = self.links.get(&path[..cut]) {
                break found;
            }
            if cut == 0 {
                return None;
            }
            cut = path[..cut].rfind(['.', '[']).unwrap_or(0);
        };
        let rest = &path[cut..];
        let inner = match (origin.path.is_empty(), rest.strip_prefix('.')) {
            (true, Some(rest)) => rest.to_owned(),
            _ => format!("{}{rest}", origin.path),
        };
        let Some(part) = origin.part.map(|i| &self.parts[i]) else {
            return Some(doc.plain(&inner));
        };
        let at = part
            .map
            .position(0, &inner)
            .unwrap_or(Position { line: 1, column: 1 });
        let outer = origin.outer.unwrap_or(at);
        Some(Src {
            file: doc.file.clone(),
            line: outer.line,
            column: outer.column,
            within: Some(Box::new(Within {
                file: part.file.clone(),
                line: at.line,
                column: at.column,
                from: origin.from.clone(),
            })),
        })
    }
}

/// Expands the includes of `doc` (files read below `dir`, the solution
/// folder; `shared` are the shared folders as written, ending in `/`);
/// returns the included files.
pub(crate) fn expand(
    doc: &mut Doc,
    dir: &Path,
    shared: &[String],
    p: &mut Problems,
) -> BTreeSet<String> {
    if !has_include(&doc.value) {
        return BTreeSet::new();
    }
    let mut x = Expander {
        doc,
        dir,
        shared,
        parts: Vec::new(),
        links: BTreeMap::new(),
        stack: vec![normal(&doc.file).unwrap_or_else(|| doc.file.clone())],
        included: BTreeSet::new(),
        p,
    };
    let value = x.value(&doc.value, &Origin::default(), "");
    let links = Links {
        parts: x.parts,
        links: x.links,
    };
    let included = x.included;
    doc.value = value;
    doc.links = Some(Box::new(links));
    included
}

fn has_include(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("include") || map.values().any(has_include),
        Value::Array(items) => items.iter().any(has_include),
        _ => false,
    }
}

/// One file an `include` names: its index in a list of files, and the
/// values it fills in (`{file, with}`).
struct Inc<'a> {
    file: &'a str,
    index: Option<usize>,
    with: Option<&'a serde_json::Map<String, Value>>,
}

/// `{include: …}` alone.
fn lone(value: &Value) -> Option<Vec<Inc<'_>>> {
    let map = value.as_object().filter(|m| m.len() == 1)?;
    files(map.get("include")?)
}

/// The files an `include` names: one text or `{file, with}`, or a list of
/// those (with their index).
fn files(value: &Value) -> Option<Vec<Inc<'_>>> {
    match value {
        Value::Array(items) if !items.is_empty() => (items.iter().enumerate())
            .map(|(i, item)| one(item, Some(i)))
            .collect(),
        Value::Array(_) => None,
        single => Some(vec![one(single, None)?]),
    }
}

/// One file of an `include`: a text, or `{file, with}`.
fn one(item: &Value, index: Option<usize>) -> Option<Inc<'_>> {
    match item {
        Value::String(file) => Some(Inc {
            file,
            index,
            with: None,
        }),
        Value::Object(map) if map.keys().all(|k| k == "file" || k == "with") => Some(Inc {
            file: map.get("file")?.as_str()?,
            index,
            with: match map.get("with") {
                None => None,
                Some(with) => Some(with.as_object()?),
            },
        }),
        _ => None,
    }
}

/// `a/./b/../c` → `a/c`; leading `..` stay. `None` for an absolute path.
pub(crate) fn normal(path: &str) -> Option<String> {
    if path.starts_with('/') {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." if out.last().is_some_and(|l| *l != "..") => {
                out.pop();
            }
            seg => out.push(seg),
        }
    }
    Some(out.join("/"))
}

struct Expander<'a, 'p> {
    doc: &'a Doc,
    dir: &'a Path,
    shared: &'a [String],
    parts: Vec<Part>,
    links: BTreeMap<String, Origin>,
    /// The files being expanded, outermost first (a cycle repeats one).
    stack: Vec<String>,
    included: BTreeSet<String>,
    p: &'p mut Problems,
}

mod data;
mod load;
mod refs;
mod relative;
mod table;
mod tests;
mod tree;
mod walk;
mod with;

pub(crate) use refs::{project as project_unreferenced, shared_files, warnings};
pub(crate) use tests::{Cases, Suite};
pub(crate) use tree::apply;
