//! Folders a solution shares with others (`shared:` in `server.yaml`), e.g.
//! one library for several servers of a project. Their library, streams and
//! other files join the solution as if they were in it; a file of the
//! solution itself wins over a shared file of the same path, an earlier
//! shared folder over a later one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use decyra_model::Code;

use crate::fields::Problems;
use crate::source::{Src, Tree, collect, place};

/// The solution folder and the folders it shares, in order.
pub(crate) struct Root {
    pub dir: PathBuf,
    pub shared: Vec<PathBuf>,
}

impl Root {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            shared: Vec::new(),
        }
    }

    /// The file `path` of the solution: its own, else the first shared
    /// folder that has it, else where the solution's own would be.
    pub fn join(&self, path: &str) -> PathBuf {
        let own = self.dir.join(path);
        if own.exists() {
            return own;
        }
        (self.shared.iter().map(|dir| dir.join(path)))
            .find(|candidate| candidate.exists())
            .unwrap_or(own)
    }
}

/// Adds the files of each shared folder (`dir` as written, relative to the
/// solution) to `tree`; their documents keep the written path as prefix. A
/// shared folder inside the solution (`shared: [parity]`) is not copied too.
pub(crate) fn add(tree: &mut Tree, root: &mut Root, shared: &[(String, Src)], p: &mut Problems) {
    // A shared folder inside the solution is read as shared, not also copied as files of its own.
    for (dir, _) in shared {
        let inside = dir.trim_start_matches("./").trim_end_matches('/');
        if !inside.is_empty() && !inside.split('/').any(|part| part == "..") {
            let prefix = format!("{inside}/");
            tree.others.retain(|path| !path.starts_with(&prefix));
        }
    }
    let mut taken: BTreeSet<String> = tree.others.iter().cloned().collect();
    taken.extend(tree.docs.iter().cloned());
    for (dir, src) in shared {
        let folder = root.dir.join(dir);
        let mut paths = Vec::new();
        if !folder.is_dir() || collect(&folder, "", &mut paths).is_err() {
            let message = format!("shared: '{dir}' is not a folder");
            p.push(src.problem(Code::MissingFile, message));
            continue;
        }
        for path in paths {
            if path == crate::source::SERVER_FILE {
                let message =
                    format!("shared: '{dir}' has its own {path}; a shared folder has none");
                p.push(src.problem(Code::Authoring, message));
            } else if taken.insert(path.clone()) {
                place(tree, &folder, &path, &format!("{dir}/"), p);
            }
        }
        root.shared.push(folder);
    }
}

/// The folders the solution at `root` shares (`shared:` of its
/// `server.yaml`), as paths below `root`; none when it has no such file.
pub fn shared_folders(root: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(root.join(crate::source::SERVER_FILE)).unwrap_or_default();
    let mut p = Vec::new();
    let server = crate::source::parse(crate::source::SERVER_FILE, &text, &mut p)
        .and_then(|doc| crate::server::parse(&doc, &mut p));
    (server.into_iter().flat_map(|s| s.shared))
        .map(|(dir, _)| root.join(dir))
        .collect()
}
