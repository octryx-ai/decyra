//! Reads a solution folder in the authoring form: `server.yaml`, the
//! streams under `streams/` and the library under `library/` are parsed
//! (strict YAML gate, positions for diagnostics); every other file is
//! listed to be copied into the bundle as it is.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use decyra_model::gate::{MAX_NODES, SourceMap};
use decyra_model::{Code, Diagnostic, Position};
use serde::Serialize;
use serde_json::Value;

/// The file that marks a folder as a solution in the authoring form.
pub const SERVER_FILE: &str = "server.yaml";
const STREAMS: &str = "streams/";
const LIBRARY: &str = "library/";

/// One parsed authoring file.
pub(crate) struct Doc {
    pub file: String,
    pub value: Value,
    pub map: SourceMap,
    /// Where values that came from included files are written
    /// (`{include: …}`); `None` when the file includes nothing.
    pub links: Option<Box<crate::include::Links>>,
}

impl Doc {
    /// Where `path` (e.g. `pipeline.processors[2].resource`) is written;
    /// inside included content, the including place with the place in the
    /// included file.
    pub fn src(&self, path: &str) -> Src {
        (self.links.as_ref())
            .and_then(|links| links.src(self, path))
            .unwrap_or_else(|| self.plain(path))
    }

    /// Where `path` of this file's own text is written.
    pub fn plain(&self, path: &str) -> Src {
        let at = self
            .map
            .position(0, path)
            .unwrap_or(Position { line: 1, column: 1 });
        Src {
            file: self.file.clone(),
            line: at.line,
            column: at.column,
            within: None,
        }
    }
}

/// A place in an authoring file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Src {
    /// The file the stream or library document is; for included content
    /// the place of the outermost `include`.
    pub file: String,
    pub line: usize,
    pub column: usize,
    /// For included content: where it is written in the included file.
    #[serde(skip)]
    pub within: Option<Box<Within>>,
}

/// A place in an included file and the `include` that brought it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Within {
    pub file: String,
    pub line: usize,
    pub column: usize,
    /// `<file>:<line>` of the `include`.
    pub from: String,
}

impl Src {
    /// Where a problem at this place is shown: the included file when the
    /// content is included (with the `include` it came from), else the
    /// place itself.
    pub fn shown(&self) -> (&str, usize, usize, Option<&str>) {
        match &self.within {
            Some(w) => (&w.file, w.line, w.column, Some(&w.from)),
            None => (&self.file, self.line, self.column, None),
        }
    }

    pub(crate) fn problem(&self, code: Code, message: impl Into<String>) -> Diagnostic {
        let (file, line, column, from) = self.shown();
        let mut message = message.into();
        if let Some(from) = from {
            message = format!("{message} (included from {from})");
        }
        let position = Position { line, column };
        Diagnostic::new(code, file, message).located(file, Some(position))
    }
}

/// The folder: parsed authoring files and the paths of all others.
pub(crate) struct Tree {
    pub server: Option<Doc>,
    pub streams: Vec<Doc>,
    pub library: Vec<Doc>,
    /// Every other file, by relative path (copied as it is).
    pub others: Vec<String>,
    /// The relative paths of the parsed files.
    pub docs: Vec<String>,
    /// Where a file of a shared folder comes from, by relative path.
    pub origins: BTreeMap<String, PathBuf>,
    /// YAML files under `library/` that hold data, not library documents:
    /// (bundle path, path as problems name it).
    pub data: Vec<(String, String)>,
    /// Data files a table reference names (`file#…`) whose includes are
    /// expanded: bundle path → the expanded value as JSON (valid YAML),
    /// written in place of the copy.
    pub expanded: BTreeMap<String, String>,
    /// The test suites (`kind: TestSuite`) under `tests/`.
    pub suites: Vec<crate::include::Suite>,
    /// The cases of the files resources name with `tests:`, by path.
    pub cases: BTreeMap<String, crate::include::Cases>,
}

pub(crate) use decyra_model::data_file::is_yaml;

/// True when `dir` holds a solution in the authoring form.
pub fn is_authoring(dir: &Path) -> bool {
    dir.join(SERVER_FILE).is_file()
}

pub(crate) fn read(root: &Path, problems: &mut Vec<Diagnostic>) -> io::Result<Tree> {
    let mut paths = Vec::new();
    collect(root, "", &mut paths)?;
    let mut tree = Tree {
        server: None,
        streams: Vec::new(),
        library: Vec::new(),
        others: Vec::new(),
        docs: Vec::new(),
        origins: BTreeMap::new(),
        data: Vec::new(),
        expanded: BTreeMap::new(),
        suites: Vec::new(),
        cases: BTreeMap::new(),
    };
    for path in paths {
        if path == SERVER_FILE {
            let text = fs::read_to_string(root.join(&path))?;
            tree.server = parse(&path, &text, problems);
            tree.docs.push(path);
        } else {
            place(&mut tree, root, &path, "", problems);
        }
    }
    Ok(tree)
}

/// Files `path` of `dir` into the tree: a stream or library document
/// (named `<prefix><path>`), else a file to copy.
pub(crate) fn place(
    tree: &mut Tree,
    dir: &Path,
    path: &str,
    prefix: &str,
    problems: &mut Vec<Diagnostic>,
) {
    let yaml = is_yaml(path);
    let stream = yaml && path.starts_with(STREAMS);
    let library = yaml && path.starts_with(LIBRARY);
    if !stream && !library {
        if !prefix.is_empty() {
            tree.origins.insert(path.to_owned(), dir.join(path));
        }
        tree.others.push(path.to_owned());
        return;
    }
    let file = format!("{prefix}{path}");
    let text = match fs::read_to_string(dir.join(path)) {
        Ok(text) => text,
        Err(error) => {
            problems.push(Diagnostic::new(Code::Io, &file, error.to_string()));
            return;
        }
    };
    tree.docs.push(path.to_owned());
    if let Some(doc) = parse(&file, &text, problems) {
        if stream {
            tree.streams.push(doc);
        } else {
            tree.library.push(doc);
        }
    }
}

/// One YAML document through the strict gate.
pub(crate) fn parse(file: &str, text: &str, problems: &mut Vec<Diagnostic>) -> Option<Doc> {
    let map = match decyra_model::gate::check(text) {
        Ok(map) => map,
        Err(refusal) => {
            let message = over_budget(&refusal.message).unwrap_or(refusal.message);
            let problem = Diagnostic::new(refusal.code, file, message);
            problems.push(problem.located(file, refusal.position));
            return None;
        }
    };
    // The gate bounds the nodes; the parser's own default (250,000) would
    // refuse a large library long before.
    let budget = serde_saphyr::budget! {
        max_nodes: MAX_NODES + 1,
        max_events: 3 * MAX_NODES,
    };
    let options = serde_saphyr::options! { strict_booleans: true, budget: budget };
    match serde_saphyr::from_str_with_options::<Value>(text, options) {
        Ok(value) => Some(Doc {
            file: file.to_owned(),
            value,
            map,
            links: None,
        }),
        Err(error) => {
            let message = error.to_string();
            let message = over_budget(&message).unwrap_or(message);
            problems.push(Diagnostic::new(Code::Yaml, file, message));
            None
        }
    }
}

/// The documents of a YAML file of today's form (several, `---`), with the
/// gate's node budget: a large generated `kind: Script` is read whole
/// (the parser's default budget would refuse it); `None` when it is no
/// valid YAML.
pub(crate) fn documents(text: &str) -> Option<Vec<Value>> {
    let budget = serde_saphyr::budget! {
        max_nodes: MAX_NODES + 1,
        max_events: 3 * MAX_NODES,
    };
    let options = serde_saphyr::options! { budget: budget };
    serde_saphyr::from_multiple_with_options::<Value>(text, options).ok()
}

/// A file over the node budget: what to do about it.
fn over_budget(message: &str) -> Option<String> {
    let nodes =
        message.contains("nodes") && (message.contains("at most") || message.contains("budget"));
    nodes.then(|| {
        format!(
            "{message}; a stream or library file may hold at most {MAX_NODES} YAML nodes: split it, one file per resource (library/<resource>.yaml)"
        )
    })
}

/// All files by relative path, sorted; dot entries are skipped like the
/// bundle loader does.
pub(crate) fn collect(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let relative = format!("{prefix}{name}");
        if fs::metadata(entry.path())?.is_dir() {
            collect(&entry.path(), &format!("{relative}/"), out)?;
        } else {
            out.push(relative);
        }
    }
    Ok(())
}
