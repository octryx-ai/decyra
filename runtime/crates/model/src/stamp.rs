//! A cheap fingerprint of a bundle directory from file metadata (path, size,
//! modification time), so that a watcher only reads and hashes the bundle
//! when something changed. Dot entries are skipped as in `load`.

use std::fs;
use std::io;
use std::path::Path;
use std::time::SystemTime;

use crate::load::at;

/// Paths with size and modification time, sorted by path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp(Vec<(String, u64, Option<SystemTime>)>);

/// The stamp of the bundle below `root`; reads no file content.
pub fn stamp_dir(root: &Path) -> io::Result<Stamp> {
    let mut entries = Vec::new();
    collect(root, "", &mut entries)?;
    entries.sort();
    Ok(Stamp(entries))
}

/// Paths and sizes of the files below `root`, sorted by path; dot entries
/// are skipped as in loading.
pub fn file_sizes(root: &Path) -> io::Result<Vec<(String, u64)>> {
    let Stamp(entries) = stamp_dir(root)?;
    Ok(entries
        .into_iter()
        .map(|(path, len, _)| (path, len))
        .collect())
}

fn collect(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, u64, Option<SystemTime>)>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir).map_err(|e| at(dir, &e))? {
        let entry = entry.map_err(|e| at(dir, &e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let relative = format!("{prefix}{name}");
        // Follows symbolic links, as reading the content does.
        let meta = fs::metadata(&path).map_err(|e| at(&path, &e))?;
        if meta.is_dir() {
            collect(&path, &format!("{relative}/"), out)?;
        } else {
            out.push((relative, meta.len(), meta.modified().ok()));
        }
    }
    Ok(())
}
