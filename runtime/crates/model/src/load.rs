//! Reads a bundle directory: YAML documents become typed resources,
//! every other file (a YAML data file too, `crate::data_file`) is kept as
//! referenced content.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::bundle::Bundle;
use crate::data_file::is_yaml;
use crate::diagnostic::{Code, Diagnostic, LoadError};
use crate::parse::parse_file;
use crate::pointer::{NoStore, Pointer, Resolve};
use crate::validate;

/// Loads and validates the bundle below `root`; a pointer file is a
/// problem (no artifact store).
pub fn load_dir(root: &Path) -> Result<Bundle, LoadError> {
    load_dir_with(root, &NoStore)
}

/// Loads and validates the bundle below `root`; pointer files become the
/// bytes `resolve` gives for them.
pub fn load_dir_with(root: &Path, resolve: &dyn Resolve) -> Result<Bundle, LoadError> {
    let (bundle, diagnostics) = load_dir_partly_with(root, resolve)?;
    if diagnostics.is_empty() {
        Ok(bundle)
    } else {
        Err(LoadError { diagnostics })
    }
}

/// Everything that loads, with the problems of the rest; for reporting all
/// problems of a draft at once. Fails only when the folder cannot be read.
pub fn load_dir_partly(root: &Path) -> Result<(Bundle, Vec<Diagnostic>), LoadError> {
    load_dir_partly_with(root, &NoStore)
}

/// As `load_dir_partly`, with pointer files resolved. The digest covers the
/// files as they are in the bundle, pointers included.
pub fn load_dir_partly_with(
    root: &Path,
    resolve: &dyn Resolve,
) -> Result<(Bundle, Vec<Diagnostic>), LoadError> {
    let files = read_tree(root).map_err(|e| LoadError {
        diagnostics: vec![Diagnostic::new(Code::Io, root.display(), e.to_string())],
    })?;
    let mut diagnostics = Vec::new();
    let mut bundle = Bundle {
        digest: digest(&files),
        ..Bundle::default()
    };
    let mut identity = Vec::new();
    for (path, bytes) in files {
        let Some(bytes) = resolved(&path, bytes, resolve, &mut bundle, &mut diagnostics) else {
            continue;
        };
        let Some((path, bytes)) = unpacked(&path, bytes, resolve, &bundle, &mut diagnostics) else {
            continue;
        };
        match String::from_utf8(bytes) {
            Ok(text) if is_yaml(&path) => {
                parse_file(&path, text, &mut bundle, &mut diagnostics, &mut identity);
            }
            Ok(text) => {
                bundle.files.insert(path, text);
            }
            Err(_) if is_yaml(&path) => diagnostics.push(Diagnostic::new(
                Code::Io,
                &path,
                "a YAML file must be UTF-8 text".to_owned(),
            )),
            // Models, tables and other binary content: kept as bytes.
            Err(binary) => {
                bundle.binaries.insert(path, binary.into_bytes());
            }
        }
    }
    finish(&mut bundle, identity, &mut diagnostics);
    Ok((bundle, diagnostics))
}

/// The identity, steps lowered to nodes, the cross-resource checks.
fn finish(bundle: &mut Bundle, identity: Vec<String>, diagnostics: &mut Vec<Diagnostic>) {
    let others = (bundle.files.iter())
        .map(|(path, text)| (path.clone(), text.as_bytes()))
        .chain(
            bundle
                .binaries
                .iter()
                .map(|(p, b)| (p.clone(), b.as_slice())),
        )
        .collect();
    bundle.identity = crate::identity::identity(identity, &others);
    crate::steps::lower(bundle, diagnostics);
    validate::check(bundle, diagnostics);
}

/// The content of a file: its own bytes, or those its pointer names.
fn resolved(
    path: &str,
    bytes: Vec<u8>,
    resolve: &dyn Resolve,
    bundle: &mut Bundle,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<u8>> {
    let pointer = match Pointer::detect(&bytes) {
        None => return Some(bytes),
        Some(Ok(pointer)) => pointer,
        Some(Err(why)) => {
            diagnostics.push(Diagnostic::new(Code::Artifact, path, why));
            return None;
        }
    };
    match resolve.bytes(&pointer) {
        Ok(content) => {
            bundle.artifacts.insert(path.to_owned(), pointer);
            Some(content)
        }
        Err(why) => {
            diagnostics.push(Diagnostic::new(Code::Artifact, path, why));
            None
        }
    }
}

/// A compressed file unpacked to the path without its suffix, which no
/// other file may hold (`crate::inflate`).
fn unpacked(
    path: &str,
    bytes: Vec<u8>,
    resolve: &dyn Resolve,
    bundle: &Bundle,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(String, Vec<u8>)> {
    match crate::inflate::inflate(path, bytes, resolve.max_inflated_bytes()) {
        Ok((name, _)) if name != path && bundle.bytes(&name).is_some() => {
            let message = format!("'{name}' is in the bundle as well");
            diagnostics.push(Diagnostic::new(Code::Duplicate, path, message));
            None
        }
        Ok(unpacked) => Some(unpacked),
        Err(why) => {
            diagnostics.push(Diagnostic::new(Code::Io, path, why));
            None
        }
    }
}

/// Digest of the bundle below `root`, without parsing it.
pub fn digest_dir(root: &Path) -> io::Result<String> {
    read_tree(root).map(|files| digest(&files))
}

/// All files by relative path. Dot entries are skipped, which also hides
/// the `..data` indirection of Kubernetes `ConfigMap` volumes.
fn read_tree(root: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    collect(root, "", &mut files)?;
    Ok(files)
}

fn collect(dir: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    for entry in fs::read_dir(dir).map_err(|e| at(dir, &e))? {
        let entry = entry.map_err(|e| at(dir, &e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let relative = format!("{prefix}{name}");
        if fs::metadata(&path).map_err(|e| at(&path, &e))?.is_dir() {
            collect(&path, &format!("{relative}/"), files)?;
        } else {
            files.insert(relative, fs::read(&path).map_err(|e| at(&path, &e))?);
        }
    }
    Ok(())
}

fn digest(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hasher = Sha256::new();
    for (path, bytes) in files {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(bytes);
        hasher.update([0]);
    }
    crate::identity::hex(&hasher.finalize())
}

/// An I/O error that names the path (a broken link or a missing file is
/// otherwise hard to find).
pub(crate) fn at(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}
