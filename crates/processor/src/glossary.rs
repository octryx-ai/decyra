//! The formula functions of a solution: `decyra catalog` (the catalog, or
//! a Markdown glossary per category) and the check's warning for library
//! functions no formula calls.
#![cfg(feature = "formula")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Result, bail};
use serde_json::Value;

/// `decyra catalog …`: the reference pages (no solution needed) or the
/// formula functions of the solution at `DECYRA_BUNDLE`.
pub fn command(args: &[String]) -> Result<()> {
    match args {
        [flag, part, dir] if flag == "--markdown" && part == "reference" => reference_command(dir),
        _ => crate::settings::Settings::from_env().and_then(|s| catalog_command(&s.bundle, args)),
    }
}

/// `decyra catalog [--markdown library|platform <dir>]`: the formula
/// functions the solution at `DECYRA_BUNDLE` can call, the platform's and
/// its libraries', each with where the solution calls it (`usedBy`); as the
/// workbench's catalog (JSON), or as a Markdown glossary of one part in
/// `dir` (one file per category and `index.md`).
pub fn catalog_command(source: &Path, args: &[String]) -> Result<()> {
    let files = if decyra_authoring::is_authoring(source) {
        decyra_authoring::compile(source, None)
            .map_err(|diagnostics| decyra_model::LoadError { diagnostics })?
            .files
    } else {
        bundle_texts(source)?
    };
    match args {
        [] => {
            let catalog = decyra_calc::catalog(&files).map_err(anyhow::Error::msg)?;
            println!("{catalog:#}");
        }
        [flag, part, dir] if flag == "--markdown" && (part == "library" || part == "platform") => {
            let cases = saved_cases(source);
            let pages = decyra_calc::glossary_with_cases(&files, part == "platform", &cases)
                .map_err(anyhow::Error::msg)?;
            std::fs::create_dir_all(dir)?;
            for (name, text) in &pages {
                std::fs::write(Path::new(dir).join(name), text)?;
            }
            println!("{} glossary pages in {dir}", pages.len());
        }
        _ => bail!("usage: decyra catalog [--markdown library|platform|reference <dir>]"),
    }
    Ok(())
}

/// `decyra catalog --markdown reference <dir>`: the reference pages of the
/// binary (steps, formula sets, library functions, stores, blocks and the
/// models), the same text as the repository's `docs/reference/`; needs no
/// solution.
pub fn reference_command(dir: &str) -> Result<()> {
    let mut pages = decyra_authoring::reference::pages();
    pages.extend(decyra_calc::reference::pages());
    pages.extend(crate::reference_pages::pages());
    std::fs::create_dir_all(dir)?;
    for (name, text) in &pages {
        std::fs::write(Path::new(dir).join(name), text)?;
    }
    println!("{} reference pages in {dir}", pages.len());
    Ok(())
}

/// The saved cases (suite, case) of the solution or bundle at `source`, for
/// the functions that name theirs as evidence; none when it does not load.
fn saved_cases(source: &Path) -> Vec<(String, String)> {
    let compiled = crate::authoring::compile(source).ok().flatten();
    let dir = compiled.as_ref().map_or(source, |c| c.dir());
    let Ok((bundle, _)) = decyra_model::load_dir_partly(dir) else {
        return Vec::new();
    };
    (bundle.test_suites.iter())
        .flat_map(|(suite, r)| {
            r.spec
                .cases
                .iter()
                .map(move |c| (suite.clone(), c.name.clone()))
        })
        .collect()
}

/// Warnings for library functions no formula of the compiled solution in
/// `dir` calls (`unused-library-function`): dead code, or a name mistyped.
/// Functions of the libraries in `shared` (from shared folders) are left
/// to the project overview.
pub(crate) fn unused_functions(dir: &Path, shared: &BTreeSet<String>) -> Vec<Value> {
    (library_functions(dir).into_iter())
        .filter(|(_, library, used)| !used && !shared.contains(library))
        .map(|(name, library, _)| unused(&name, &library, "the solution"))
        .collect()
}

/// The project overview (of the project at `root`) with a warning for each
/// function of a shared library that no server's formulas call.
pub(crate) fn with_shared_functions(root: &Path) -> impl Fn(Value) -> Value + '_ {
    move |mut overview| {
        let servers = overview["servers"].as_array().cloned().unwrap_or_default();
        let mut calls: BTreeMap<(String, String), bool> = BTreeMap::new();
        for server in &servers {
            let path = root.join(server["path"].as_str().unwrap_or_default());
            let Ok(Some(written)) = crate::authoring::compile(&path) else {
                continue;
            };
            for (name, library, used) in library_functions(written.dir()) {
                if written.shared_functions().contains(&library) {
                    *calls.entry((name, library)).or_default() |= used;
                }
            }
        }
        if let Some(warnings) = overview["warnings"].as_array_mut() {
            for ((name, library), _) in calls.iter().filter(|(_, used)| !**used) {
                warnings.push(unused(name, library, "the project"));
            }
        }
        overview
    }
}

/// (name, library, called) of every library function of the compiled
/// solution in `dir`.
fn library_functions(dir: &Path) -> Vec<(String, String, bool)> {
    let Ok(files) = bundle_texts(dir) else {
        return Vec::new();
    };
    let Ok(catalog) = decyra_calc::catalog(&files) else {
        return Vec::new();
    };
    let functions = catalog["functions"].as_array().cloned().unwrap_or_default();
    (functions.iter())
        .filter(|f| f["origin"] == "library")
        .map(|f| {
            let text = |key: &str| f[key].as_str().unwrap_or("?").to_owned();
            (text("name"), text("library"), f.get("usedBy").is_some())
        })
        .collect()
}

/// The warning for library function `name` that no formula of `whole` calls.
fn unused(name: &str, library: &str, whole: &str) -> Value {
    let message = format!(
        "library function {name} (library {library}) is called by no formula of {whole}; call it or remove it"
    );
    serde_json::json!({"code": "unused-library-function", "message": message,
                       "params": {"name": name, "library": library}})
}

/// Warnings `untyped-read` of the formula steps of the compiled solution in
/// `dir` (an untyped name of a set with types read before it is assigned).
pub(crate) fn untyped_reads(dir: &Path) -> Vec<Value> {
    let ports = block_ports(dir);
    bundle_texts(dir).map_or_else(
        |_| Vec::new(),
        |files| decyra_calc::untyped_reads(&files, &ports),
    )
}

/// The ports of the model blocks of the compiled solution in `dir`: the
/// types their results bring; none when it does not load.
fn block_ports(dir: &Path) -> decyra_calc::model_types::PortsMap {
    let registry = decyra_sdk::Registry::linked();
    decyra_model::load_dir(dir).map_or_else(
        |_| BTreeMap::new(),
        |bundle| decyra_engine::block_ports(&bundle, &registry),
    )
}

/// Notes of the compiled solution in `dir` (`redundant-type`,
/// `model-type`, `type-differs`, `auto-local`); never warnings.
pub(crate) fn redundant_types(dir: Option<&Path>) -> Vec<Value> {
    let Some(dir) = dir else {
        return Vec::new();
    };
    let ports = block_ports(dir);
    let files = bundle_texts(dir).ok();
    files.map_or_else(Vec::new, |files| {
        decyra_calc::redundant_types(&files, &ports)
    })
}

/// The text files of a bundle folder by relative path.
fn bundle_texts(dir: &Path) -> Result<std::collections::BTreeMap<String, String>> {
    let mut out = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d)? {
            let path = entry?.path();
            if path.is_dir() {
                todo.push(path);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                let rel = path
                    .strip_prefix(dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, text);
            }
        }
    }
    Ok(out)
}
