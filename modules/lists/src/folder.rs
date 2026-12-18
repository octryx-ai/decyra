//! The files of a list folder as read, from disk or from the bundle: list
//! files (`*.csv`, `*.json`) and the optional manifest and its signature.
//! The digest over all of them names the state (`generation`).

use std::collections::BTreeMap;
use std::path::Path;

use crate::contract::{MANIFEST, SIGNATURE};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    /// Where it was read, for messages.
    pub origin: String,
    /// List files by file name.
    pub files: BTreeMap<String, Vec<u8>>,
    pub manifest: Option<Vec<u8>>,
    pub signature: Option<Vec<u8>>,
}

/// The list name a file stands for: its name without `.csv` or `.json`.
pub fn list_name(file: &str) -> Option<&str> {
    file.strip_suffix(".csv")
        .or_else(|| file.strip_suffix(".json"))
        .filter(|name| !name.is_empty())
}

impl Folder {
    /// A folder on disk, or a single list file.
    pub fn read(path: &Path) -> Result<Self, String> {
        let mut folder = Self {
            origin: path.display().to_string(),
            ..Self::default()
        };
        let io = |e: std::io::Error| format!("{}: {e}", path.display());
        if path.is_file() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            folder.add(&name.unwrap_or_default(), std::fs::read(path).map_err(io)?);
            return Ok(folder);
        }
        for item in std::fs::read_dir(path).map_err(io)? {
            let item = item.map_err(io)?;
            if item.file_type().map_err(io)?.is_file() {
                let name = item.file_name().to_string_lossy().into_owned();
                if name == MANIFEST || name == SIGNATURE || list_name(&name).is_some() {
                    folder.add(&name, std::fs::read(item.path()).map_err(io)?);
                }
            }
        }
        Ok(folder)
    }

    /// The files of bundle folder `dir` (not below it).
    pub fn from_bundle(dir: &str, paths: &[&str], bytes: impl Fn(&str) -> Option<Vec<u8>>) -> Self {
        let mut folder = Self {
            origin: dir.to_owned(),
            ..Self::default()
        };
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        for path in paths {
            let Some(name) = path.strip_prefix(&prefix).filter(|n| !n.contains('/')) else {
                continue;
            };
            if let Some(content) = bytes(path) {
                folder.add(name, content);
            }
        }
        folder
    }

    fn add(&mut self, name: &str, content: Vec<u8>) {
        match name {
            MANIFEST => self.manifest = Some(content),
            SIGNATURE => self.signature = Some(content),
            _ if list_name(name).is_some() => {
                self.files.insert(name.to_owned(), content);
            }
            _ => {}
        }
    }

    /// SHA-256 over every file, sorted by name, each `name \0 content \0`.
    pub fn digest(&self) -> String {
        let mut all: Vec<(&str, &[u8])> = (self.files.iter())
            .map(|(name, content)| (name.as_str(), content.as_slice()))
            .collect();
        all.extend(self.manifest.as_deref().map(|m| (MANIFEST, m)));
        all.extend(self.signature.as_deref().map(|s| (SIGNATURE, s)));
        all.sort_unstable_by_key(|(name, _)| *name);
        let mut framed = Vec::new();
        for (name, content) in all {
            framed.extend_from_slice(name.as_bytes());
            framed.push(0);
            framed.extend_from_slice(content);
            framed.push(0);
        }
        decyra_sdk::sha256_hex(&framed)
    }
}
