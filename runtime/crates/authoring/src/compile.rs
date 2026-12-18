//! The authoring form → today's bundle. Deterministic: the same folder gives
//! the same files byte for byte. Generated documents go under
//! `decyra-compiled/`; every other file is copied as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use decyra_model::{Code, Diagnostic};

use crate::emit::{Lines, OUT_DIR, Writer};
use crate::fields::Problems;
use crate::library::Library;
use crate::out_stream::{Env, Scripts};
use crate::shared::Root;
use crate::source::{Tree, read};
use crate::stream::Stream;

/// A compiled solution: the generated files and the files to copy.
#[derive(Debug, Clone)]
pub struct Compiled {
    /// Generated files by bundle path: under `decyra-compiled/`, and the
    /// data files whose includes were expanded (at their own path).
    pub files: BTreeMap<String, String>,
    /// Files of the solution copied as they are, by relative path.
    pub copies: Vec<String>,
    /// Where a copied file of a shared folder comes from (`shared:`), by
    /// relative path; the others are in the solution folder.
    pub origins: BTreeMap<String, PathBuf>,
    /// Compiled line → authoring place.
    pub lines: Lines,
    /// What deserves a look but does not stop the solution
    /// (`unused-library-entry`, `profile-time-unit`).
    pub warnings: Vec<Diagnostic>,
    /// The function libraries of shared folders (by `library:` name): the
    /// project overview judges whether they are used, not the server.
    pub shared_functions: BTreeSet<String>,
    /// Test pipelines of shared resources no stream of the server uses
    /// (`crate::unused::shared_unused_tests`).
    pub shared_unused: BTreeSet<String>,
}

/// What a folder holds once parsed: server, library and streams.
pub(crate) struct Parsed {
    pub root: Root,
    pub tree: Tree,
    pub server: Option<crate::server::Server>,
    pub library: Library,
    pub streams: Vec<Stream>,
}

pub(crate) fn parse(root: &Path, p: &mut Problems) -> Result<Parsed, Vec<Diagnostic>> {
    let tree = read(root, p)
        .map_err(|e| vec![Diagnostic::new(Code::Io, root.display(), e.to_string())])?;
    Ok(parse_tree(tree, root, p))
}

/// As `parse`, from an already-read tree (a solution's, or a unit's wrap).
pub(crate) fn parse_tree(mut tree: Tree, root: &Path, p: &mut Problems) -> Parsed {
    let mut server = (tree.server.as_ref()).and_then(|doc| crate::server::parse(doc, p));
    let mut root = Root::new(root);
    if let Some(server) = &server {
        crate::shared::add(&mut tree, &mut root, &server.shared, p);
    }
    let shared: Vec<String> = (server.iter().flat_map(|s| &s.shared))
        .map(|(dir, _)| dir.clone())
        .collect();
    crate::include::apply(&mut tree, &root, &shared, p);
    let mut library = Library::default();
    for doc in &tree.library {
        crate::library::parse(doc, &mut library, p);
    }
    crate::closed::mark_units(&tree, &mut library);
    if let Some(server) = &mut server {
        server.share_stores(&library.stores, p);
    }
    let mut streams = streams(&tree, p);
    crate::library_blocks::resolve(&mut library, &mut streams, p);
    Parsed {
        root,
        tree,
        server,
        library,
        streams,
    }
}

/// The streams of every stream file; a name may be taken once.
fn streams(tree: &Tree, p: &mut Problems) -> Vec<Stream> {
    let parsed = (tree.streams.iter()).flat_map(|doc| crate::stream::parse(doc, p));
    let mut streams: Vec<Stream> = Vec::new();
    for stream in parsed.collect::<Vec<_>>() {
        if let Some(first) = streams.iter().find(|s| s.name == stream.name) {
            let message = format!(
                "stream '{}' is already defined in {}",
                stream.name, first.src.file
            );
            p.push(stream.src.problem(Code::Duplicate, message));
        } else {
            streams.push(stream);
        }
    }
    streams
}

/// Compiles the solution at `root`; with `role`, only the streams that
/// run on that role (`roles:` in `server.yaml`).
pub fn compile(root: &Path, role: Option<&str>) -> Result<Compiled, Vec<Diagnostic>> {
    let mut p = Vec::new();
    let parsed = parse(root, &mut p)?;
    finish(parsed, role, p)
}

/// The rest of a compile after parsing (shared by `compile` and
/// `compile_unit`).
pub(crate) fn finish(
    parsed: Parsed,
    role: Option<&str>,
    mut p: Problems,
) -> Result<Compiled, Vec<Diagnostic>> {
    let selected = select(&parsed, role, &mut p);
    let (w, scripts, copies) = generate(&parsed, &selected, role.is_some(), &mut p);
    reserved(&parsed, &mut p);
    crate::library_blocks::check(&parsed, &mut p);
    crate::library_blocks::check_set_types(&parsed, &mut p);
    crate::names::check(&parsed, &mut p);
    if !p.is_empty() {
        return Err(p);
    }
    let (mut files, lines) = w.finish();
    files.extend(parsed.tree.expanded.clone());
    generated(&parsed, &scripts, &mut files);
    let sources = serde_json::to_string(&lines).unwrap_or_default();
    files.insert(format!("{OUT_DIR}/sources.json"), sources);
    let role = role.map(|role| (role, &selected));
    let mut warnings = crate::unused::warnings(&parsed, role);
    warnings.extend(crate::include::warnings(&parsed));
    warnings.extend(crate::functions::warnings(&parsed.library.functions));
    let known = crate::producers::Known::new(&parsed);
    warnings.extend(crate::time_unit::warnings(&known, Some(&selected)));
    drop(known);
    let shared_functions = (parsed.library.functions.iter())
        .filter(|f| crate::unused::shared(&parsed, &f.source))
        .filter_map(|f| f.value["library"].as_str().map(str::to_owned))
        .collect();
    let shared_unused = crate::unused::shared_unused_tests(&parsed);
    let mut origins = parsed.tree.origins;
    origins.retain(|path, _| copies.contains(path));
    Ok(Compiled {
        files,
        copies,
        origins,
        lines,
        warnings,
        shared_functions,
        shared_unused,
    })
}

/// Every formula of the solution's formula sets and library functions,
/// where it is written (`decyra fmt`); the solution's problems when it does
/// not parse.
pub fn formula_texts(root: &Path) -> Result<Vec<crate::FormulaText>, Vec<Diagnostic>> {
    let mut p = Vec::new();
    let parsed = parse(root, &mut p)?;
    if !p.is_empty() {
        return Err(p);
    }
    Ok(parsed.library.formula_texts)
}

/// The documents of the server, the selected streams, resource tests,
/// blocks and scripts, and the files to copy; for a role only what its
/// The files the compiler adds itself: the unset script, the type catalogues.
fn generated(parsed: &Parsed, scripts: &Scripts, files: &mut BTreeMap<String, String>) {
    if scripts.contains_key(crate::out_stream::UNSET) {
        files.insert(format!("{OUT_DIR}/unset.rhai"), "()\n".to_owned());
    }
    crate::type_catalogs::files(&parsed.library, files);
}

/// streams use (`crate::role`).
fn generate(
    parsed: &Parsed,
    selected: &BTreeSet<String>,
    role: bool,
    p: &mut Problems,
) -> (Writer, Scripts, Vec<String>) {
    let root = &parsed.root;
    let env = Env {
        lib: &parsed.library,
        server: parsed.server.as_ref(),
        root,
        cases: &parsed.tree.cases,
    };
    let mut w = Writer::default();
    let mut scripts = Scripts::new();
    for stream in parsed.streams.iter().filter(|s| selected.contains(&s.name)) {
        crate::out_stream::write(stream, &env, &mut w, &mut scripts, p);
    }
    let used = role.then(|| crate::role::resources(parsed, selected));
    let tested = (parsed.library.resources.iter()).filter(|r| r.tests.is_some());
    for resource in tested.filter(|r| used.as_ref().is_none_or(|u| u.contains(&r.key()))) {
        crate::out_stream::resource_tests(resource, &env, &mut w, &mut scripts, p);
    }
    crate::suites::write(parsed, role.then_some(selected), &mut w);
    let known = crate::blocks::known(parsed);
    crate::blocks::write(&env, &known, &mut w, &mut scripts, p);
    let copies: Vec<String> = (parsed.tree.others.iter())
        .filter(|f| !role || crate::role::keeps(parsed, f, selected))
        .cloned()
        .collect();
    if let Some(server) = &parsed.server {
        let stores = role.then(|| crate::role::stores(parsed, &copies, &w, &scripts));
        crate::out_server::write(server, root, stores.as_ref(), &mut w, p);
    }
    crate::script_modules::add(parsed, &mut scripts, p);
    write_scripts(&scripts, &mut w);
    // After every other generated text: they may call library blocks.
    crate::functions::write(&parsed.library.functions, &mut w);
    crate::library_blocks::write(parsed, &copies, &scripts, &mut w);
    (w, scripts, copies)
}

/// No file of the solution may sit where compiled files go.
fn reserved(parsed: &Parsed, p: &mut Problems) {
    let prefix = format!("{OUT_DIR}/");
    if let Some(taken) = parsed.tree.others.iter().find(|f| f.starts_with(&prefix)) {
        let message = format!("'{prefix}' is reserved for compiled files");
        p.push(Diagnostic::new(Code::Duplicate, taken, message));
    }
}

/// The streams to compile: all, or those of `role`.
fn select(parsed: &Parsed, role: Option<&str>, p: &mut Problems) -> BTreeSet<String> {
    let all: BTreeSet<String> = parsed.streams.iter().map(|s| s.name.clone()).collect();
    let Some(server) = &parsed.server else {
        p.push(Diagnostic::new(
            Code::Authoring,
            crate::source::SERVER_FILE,
            "expected `server: <name>`",
        ));
        return all;
    };
    for (name, streams) in &server.roles {
        for missing in streams.iter().filter(|s| !all.contains(*s)) {
            let message = format!("role '{name}' names stream '{missing}', which does not exist");
            p.push(server.src.problem(Code::MissingRef, message));
        }
    }
    match role {
        None => all,
        Some(role) => {
            if let Some(streams) = server.roles.get(role) {
                streams.iter().cloned().collect()
            } else {
                p.push(server.src.problem(
                    Code::MissingRef,
                    format!("no role '{role}' in server.yaml (roles:)"),
                ));
                BTreeSet::new()
            }
        }
    }
}

fn write_scripts(scripts: &Scripts, w: &mut Writer) {
    let file = format!("{OUT_DIR}/scripts.yaml");
    for (name, (path, src)) in scripts {
        let spec = serde_json::json!({"file": path});
        w.whole(&file, "Script", name, &spec, src);
    }
}

/// Writes the compiled bundle to `out`: the copies, then the generated files.
pub fn write(root: &Path, compiled: &Compiled, out: &Path) -> io::Result<()> {
    let generated = compiled
        .files
        .iter()
        .map(|(path, text)| (path, text.as_bytes().to_vec()));
    for path in &compiled.copies {
        let target = out.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let source = (compiled.origins.get(path)).map_or_else(|| root.join(path), PathBuf::clone);
        fs::copy(source, &target)?;
    }
    for (path, bytes) in generated {
        let target = out.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, bytes)?;
    }
    Ok(())
}
