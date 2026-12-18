//! Loading a closed calculation unit (a folder with `calc.yaml`, no
//! `server.yaml`): the unit is wrapped in memory as a one-stream solution and
//! compiled exactly as the project compiles it.

use std::fs;
use std::io;
use std::path::Path;

use decyra_model::{Code, Diagnostic};

use std::collections::BTreeSet;

use crate::compile::{Compiled, finish, parse_tree};
use crate::fields::Problems;
use crate::library::Library;
use crate::source::{SERVER_FILE, Tree, is_yaml, parse as parse_doc, read};

/// Compiles a closed calculation unit (a folder with `calc.yaml`, no
/// `server.yaml`): the unit is wrapped in memory as a one-stream solution,
/// so it compiles to the same thing the project does.
pub fn compile_unit(root: &Path) -> Result<Compiled, Vec<Diagnostic>> {
    let mut p = Vec::new();
    let tree = read_unit(root, &mut p)
        .map_err(|e| vec![Diagnostic::new(Code::Io, root.display(), e.to_string())])?;
    let parsed = parse_tree(tree, root, &mut p);
    finish(parsed, None, p)
}

/// The tree of a closed unit folder: the project reader over it (its files
/// become copies, since none sit under `library/`/`streams/`), then every
/// top-level library document (`calc.yaml`, `functions.yaml`, …) promoted to
/// a library document, and a server and a stream that runs the unit's
/// resource injected in memory.
fn read_unit(root: &Path, p: &mut Problems) -> io::Result<Tree> {
    let mut tree = read(root, p)?;
    let top: Vec<String> = (tree.others.iter())
        .filter(|f| !f.contains('/') && is_yaml(f))
        .cloned()
        .collect();
    let mut label = "unit".to_owned();
    for file in top {
        let Ok(text) = fs::read_to_string(root.join(&file)) else {
            continue;
        };
        let Some(doc) = parse_doc(&file, &text, p) else {
            continue;
        };
        // A library document declares `library:`; data files (inputs, types …) do not.
        if !doc
            .value
            .get("library")
            .is_some_and(serde_json::Value::is_string)
        {
            continue;
        }
        if let Some(resource) = doc.value["processor_resources"][0]["label"].as_str() {
            resource.clone_into(&mut label);
        }
        tree.others.retain(|f| f != &file);
        tree.docs.push(file);
        tree.library.push(doc);
    }
    if let Some(server) = parse_doc(SERVER_FILE, "server: unit\n", p) {
        tree.server = Some(server);
    }
    let stream =
        format!("input: {{http: POST /unit}}\npipeline:\n  steps:\n    - resource: {label}\n");
    if let Some(doc) = parse_doc("streams/unit.yaml", &stream, p) {
        tree.streams.push(doc);
    }
    Ok(tree)
}

/// Whether `dir` is a closed calculation unit (a `calc.yaml`, no `server.yaml`).
pub fn is_unit(dir: &Path) -> bool {
    dir.join("calc.yaml").is_file() && !dir.join(SERVER_FILE).is_file()
}

/// Finds the closed units (a `calc.yaml` with a `functions.yaml` beside it):
/// records their directories on the library, and tags each such
/// `functions.yaml`'s functions with its unit, so they load as unit-local.
pub(crate) fn mark_units(tree: &Tree, library: &mut Library) {
    let dir = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d).to_owned();
    let base = |p: &str| p.rsplit_once('/').map_or(p, |(_, b)| b).to_owned();
    let files: Vec<&str> = tree.library.iter().map(|d| d.file.as_str()).collect();
    let mut units = BTreeSet::new();
    for file in &files {
        if base(file) == "functions.yaml" {
            let d = dir(file);
            if files.iter().any(|f| dir(f) == d && base(f) == "calc.yaml") {
                units.insert(d);
            }
        }
    }
    for functions in &mut library.functions {
        let d = dir(&functions.source);
        if units.contains(&d) {
            functions.value["unit"] = serde_json::json!(d);
        }
    }
    library.unit_dirs = units;
}
