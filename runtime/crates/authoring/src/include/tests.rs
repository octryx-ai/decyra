//! Includes in test files: a suite `tests/<stream>.yaml` (`kind:
//! TestSuite`) and the file a resource's `tests:` names (`cases: […]`) may
//! split themselves with `include` as a library document does (`cases:
//! {include: [cases/rec-0.yaml, …]}`, `given: {include: …}` in a case;
//! paths relative to the file, the same forms and checks). A suite that
//! includes is written expanded in place of its copy, one case per line;
//! the included files belong to it alone. For every case the compiler
//! keeps where it is written, so a failing case names its file and line.

use std::collections::BTreeSet;

use decyra_model::{Code, Position};
use serde_json::Value;

use super::{expand, has_include, normal};
use crate::fields::Problems;
use crate::shared::Root;
use crate::source::{Doc, Src, Tree, is_yaml};

/// A test suite file of the solution.
pub(crate) struct Suite {
    /// Its bundle path.
    pub path: String,
    /// Per suite (`metadata.name`): its cases by name, with where each is
    /// written.
    pub places: Vec<(String, Vec<(String, Src)>)>,
    /// When it includes others: the expanded document, written in place of
    /// the copy.
    pub doc: Option<Doc>,
}

/// The cases of a resource's `tests:` file, each with where it is written.
pub(crate) type Cases = Vec<(Value, Src)>;

/// Reads the suites under `tests/` and the files resources name with
/// `tests:` (the library's own are library documents, already expanded);
/// `prefixes` are the shared folders (normalised, `/`).
pub(super) fn apply(tree: &mut Tree, root: &Root, prefixes: &[String], p: &mut Problems) {
    for doc in tree.library.iter().filter(|d| is_cases(&d.value)) {
        tree.cases.insert(doc.file.clone(), cases(doc, p));
    }
    let named = named(tree);
    let candidates: Vec<String> = (tree.others.iter())
        .filter(|f| is_yaml(f) && !tree.origins.contains_key(*f))
        .filter(|f| f.starts_with("tests/") || named.contains(*f))
        .cloned()
        .collect();
    let mut included = BTreeSet::new();
    let mut gone = BTreeSet::new();
    for file in candidates {
        let Ok(text) = std::fs::read_to_string(root.dir.join(&file)) else {
            continue;
        };
        let mut x = Read {
            tree,
            root,
            prefixes,
            included: &mut included,
            p,
        };
        if x.file(&file, &text) {
            gone.insert(file);
        }
    }
    tree.others
        .retain(|f| !gone.contains(f) && !normal(f).is_some_and(|n| included.contains(&n)));
}

/// The files the resources of the library name with `tests:`.
fn named(tree: &Tree) -> BTreeSet<String> {
    let resources = (tree.library.iter())
        .filter_map(|doc| doc.value.get("processor_resources")?.as_array())
        .flatten();
    (resources.filter_map(|r| r.get("tests")?.as_str()))
        .map(str::to_owned)
        .collect()
}

/// The cases of a resource: a mapping with `cases` and nothing that makes
/// it a document of its own.
fn is_cases(value: &Value) -> bool {
    let Value::Object(map) = value else {
        return false;
    };
    map.contains_key("cases")
        && !["processor_resources", "kind", "apiVersion"]
            .iter()
            .any(|k| map.contains_key(*k))
}

fn is_suite(value: &Value) -> bool {
    value.get("kind").and_then(Value::as_str) == Some("TestSuite")
}

/// The cases of `doc` (`cases:`), each with where it is written.
fn cases(doc: &Doc, p: &mut Problems) -> Cases {
    let list = doc.value.get("cases").and_then(Value::as_array);
    if list.is_none() {
        let message = "expected `cases: [...]`";
        p.push(doc.src("cases").problem(Code::Authoring, message));
    }
    (list.into_iter().flatten().enumerate())
        .map(|(i, case)| (case.clone(), doc.src(&format!("cases[{i}]"))))
        .collect()
}

struct Read<'a> {
    tree: &'a mut Tree,
    root: &'a Root,
    prefixes: &'a [String],
    included: &'a mut BTreeSet<String>,
    p: &'a mut Problems,
}

impl Read<'_> {
    /// One file: a suite or a resource's cases; true when it leaves the
    /// copies (it was expanded).
    fn file(&mut self, file: &str, text: &str) -> bool {
        let Some(values) = crate::source::documents(text) else {
            return false;
        };
        let single_cases = values.len() == 1 && is_cases(&values[0]);
        if !single_cases && (values.is_empty() || !values.iter().all(is_suite)) {
            return false;
        }
        let include = values.iter().any(has_include);
        if values.len() > 1 {
            if include {
                let message = "a test file with `include` holds one document (no `---`)";
                let at = Position { line: 1, column: 1 };
                let problem = decyra_model::Diagnostic::new(Code::Authoring, file, message);
                self.p.push(problem.located(file, Some(at)));
            } else {
                self.several(file, text, &values);
            }
            return false;
        }
        // Without includes the bundle loader reports what is wrong.
        let mut own = Vec::new();
        let Some(mut doc) = crate::source::parse(file, text, &mut own) else {
            return false;
        };
        if include {
            self.p.extend(own);
            let dir = &self.root.dir;
            (self.included).extend(expand(&mut doc, dir, self.prefixes, self.p));
        }
        if single_cases {
            self.tree.cases.insert(file.to_owned(), cases(&doc, self.p));
            return include;
        }
        let places = vec![places(&doc.value, |path| doc.src(path))];
        let doc = include.then_some(doc);
        let path = file.to_owned();
        self.tree.suites.push(Suite { path, places, doc });
        include
    }

    /// A file of several suites (`---`), none including: where its cases
    /// are written.
    fn several(&mut self, file: &str, text: &str, values: &[Value]) {
        let Ok(map) = decyra_model::gate::check(text) else {
            return;
        };
        let places = (values.iter().enumerate())
            .map(|(i, value)| {
                places(value, |path| {
                    let at = map.position(i, path);
                    let at = at.unwrap_or(Position { line: 1, column: 1 });
                    Src {
                        file: file.to_owned(),
                        line: at.line,
                        column: at.column,
                        within: None,
                    }
                })
            })
            .collect();
        let path = file.to_owned();
        self.tree.suites.push(Suite {
            path,
            places,
            doc: None,
        });
    }
}

/// The suite's name and its cases by name, placed by `src`.
fn places(value: &Value, src: impl Fn(&str) -> Src) -> (String, Vec<(String, Src)>) {
    let name = value.pointer("/metadata/name").and_then(Value::as_str);
    let list = value.pointer("/spec/cases").and_then(Value::as_array);
    let cases = (list.into_iter().flatten().enumerate())
        .filter_map(|(i, case)| {
            let name = case.get("name")?.as_str()?.to_owned();
            Some((name, src(&format!("spec.cases[{i}]"))))
        })
        .collect();
    (name.unwrap_or_default().to_owned(), cases)
}
