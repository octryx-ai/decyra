//! Writes the compiled bundle documents as YAML whose values are JSON flow
//! (one step per line) and keeps, for every written line, the place in the
//! authoring files it came from, so a load problem of the compiled bundle
//! can be shown there (`Lines::locate`).

use std::collections::BTreeMap;

use decyra_model::API_VERSION;
use serde::Serialize;
use serde_json::Value;

use crate::source::Src;

/// Where generated files go inside the bundle.
pub const OUT_DIR: &str = "decyra-compiled";

/// For every compiled file, its lines → the authoring place they came from.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Lines {
    pub files: BTreeMap<String, BTreeMap<usize, Src>>,
    /// Pipeline → step (node) → where it was written; for problems and
    /// traces that name a node rather than a line.
    pub steps: BTreeMap<String, BTreeMap<String, Src>>,
    /// Pipeline → step of a library formula set → where each entry of the
    /// set is written.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub formulas: BTreeMap<String, BTreeMap<String, Vec<(String, Src)>>>,
    /// Test suite → its cases by name, with where each is written; a
    /// failing case names its place.
    #[serde(skip)]
    pub cases: BTreeMap<String, Vec<(String, Src)>>,
    /// Library formula set → the (pipeline, step) that run it.
    #[serde(skip)]
    pub sets: BTreeMap<String, Vec<(String, String)>>,
}

impl Lines {
    /// Where case `case` of test suite `suite` is written.
    pub fn case(&self, suite: &str, case: &str) -> Option<&Src> {
        let cases = self.cases.get(suite)?;
        cases
            .iter()
            .find(|(name, _)| name == case)
            .map(|(_, src)| src)
    }

    /// The authoring place of `line` in compiled `file`: the nearest mapped
    /// line at or above it.
    pub fn locate(&self, file: &str, line: usize) -> Option<&Src> {
        let lines = self.files.get(file)?;
        lines.range(..=line).next_back().map(|(_, src)| src)
    }

    /// Where step `node` of `pipeline` was written.
    pub fn step(&self, pipeline: &str, node: &str) -> Option<&Src> {
        self.steps.get(pipeline)?.get(node)
    }

    /// The entry of a library formula set a problem of step `node` names
    /// (`formula set, 'gross' (entry 3): …`), with its written position
    /// (from 1): by name when the set names it once, else by the number
    /// (the order the entries run).
    pub fn formula_entry(
        &self,
        pipeline: &str,
        node: &str,
        message: &str,
    ) -> Option<(usize, &Src)> {
        let entries = self.formulas.get(pipeline)?.get(node)?;
        let (_, rest) = message.split_once("formula set, ")?;
        let named = (rest.strip_prefix('\''))
            .and_then(|r| r.split_once('\''))
            .map(|(n, _)| n);
        let mut same = (entries.iter().enumerate()).filter(|(_, (n, _))| Some(n.as_str()) == named);
        if let (Some((at, (_, src))), None) = (same.next(), same.next()) {
            return Some((at + 1, src));
        }
        let (_, rest) = rest.split_once("(entry ")?;
        let number: usize = rest.split(')').next()?.parse().ok()?;
        Some((number, &entries.get(number.checked_sub(1)?)?.1))
    }
}

/// One compiled file in the making.
#[derive(Default)]
pub(crate) struct FileOut {
    text: String,
    lines: usize,
    map: BTreeMap<usize, Src>,
}

impl FileOut {
    pub fn line(&mut self, text: &str, src: Option<&Src>) {
        self.lines += 1;
        self.text.push_str(text);
        self.text.push('\n');
        if let Some(src) = src {
            self.map.insert(self.lines, src.clone());
        }
    }

    /// `<indent><key>: <value as JSON>`.
    pub fn field(&mut self, indent: usize, key: &str, value: &Value, src: Option<&Src>) {
        let line = format!("{:indent$}{key}: {}", "", json(value));
        self.line(&line, src);
    }
}

/// Compact JSON, which is valid YAML flow.
pub(crate) fn json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[derive(Default)]
pub(crate) struct Writer {
    files: BTreeMap<String, FileOut>,
    steps: BTreeMap<String, BTreeMap<String, Src>>,
    formulas: BTreeMap<String, BTreeMap<String, Vec<(String, Src)>>>,
    cases: BTreeMap<String, Vec<(String, Src)>>,
    sets: BTreeMap<String, Vec<(String, String)>>,
}

impl Writer {
    /// A generated file written line by line (a test suite in place of
    /// its copy).
    pub fn file(&mut self, file: &str) -> &mut FileOut {
        self.files.entry(file.to_owned()).or_default()
    }

    /// Remembers where the cases of test suite `suite` are written.
    pub fn cases(&mut self, suite: &str, cases: &[(String, Src)]) {
        self.cases.insert(suite.to_owned(), cases.to_vec());
    }

    /// Starts a document in `file` and returns it at `spec:`.
    pub fn doc(&mut self, file: &str, kind: &str, name: &str, src: &Src) -> &mut FileOut {
        let out = self.header(file, kind, name, src);
        out.line("spec:", Some(src));
        out
    }

    /// A whole document whose spec is one JSON line.
    pub fn whole(&mut self, file: &str, kind: &str, name: &str, spec: &Value, src: &Src) {
        self.header(file, kind, name, src)
            .field(0, "spec", spec, Some(src));
    }

    fn header(&mut self, file: &str, kind: &str, name: &str, src: &Src) -> &mut FileOut {
        let out = self.files.entry(file.to_owned()).or_default();
        if out.lines > 0 {
            out.line("---", Some(src));
        }
        out.line(&format!("apiVersion: {API_VERSION}"), Some(src));
        out.line(&format!("kind: {kind}"), Some(src));
        let name = json(&Value::String(name.to_owned()));
        out.line(&format!("metadata: {{name: {name}}}"), Some(src));
        out
    }

    /// The text of every file written so far.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.files.values().map(|out| out.text.as_str())
    }

    /// A generated file that is not a document (a script).
    pub fn text(&mut self, file: &str, text: &str) {
        let out = self.files.entry(file.to_owned()).or_default();
        text.clone_into(&mut out.text);
    }

    /// Remembers where step `node` of `pipeline` was written.
    pub fn step(&mut self, pipeline: &str, node: &str, src: &Src) {
        let steps = self.steps.entry(pipeline.to_owned()).or_default();
        steps.insert(node.to_owned(), src.clone());
    }

    /// Remembers where the entries of the formula set of step `node` are.
    /// Remembers that step `node` of `pipeline` runs library set `set`.
    pub fn set_step(&mut self, set: &str, pipeline: &str, node: &str) {
        let steps = self.sets.entry(set.to_owned()).or_default();
        steps.push((pipeline.to_owned(), node.to_owned()));
    }

    pub fn formula(&mut self, pipeline: &str, node: &str, entries: &[(String, Src)]) {
        let steps = self.formulas.entry(pipeline.to_owned()).or_default();
        steps.insert(node.to_owned(), entries.to_vec());
    }

    /// The files by path and where their lines came from.
    pub fn finish(self) -> (BTreeMap<String, String>, Lines) {
        let mut lines = Lines {
            steps: self.steps,
            formulas: self.formulas,
            cases: self.cases,
            sets: self.sets,
            ..Lines::default()
        };
        let mut files = BTreeMap::new();
        for (path, out) in self.files {
            lines.files.insert(path.clone(), out.map);
            files.insert(path, out.text);
        }
        (files, lines)
    }
}
