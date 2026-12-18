//! A draft bundle as the studio sends it: files by path, text as is and
//! binaries in base64. It is written to a private temporary directory for
//! one call and removed afterwards.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;

use super::coded::Coded;

#[derive(Deserialize)]
pub struct Draft {
    /// Text files by bundle-relative path.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Binary files (models, databases) by path, base64.
    #[serde(default)]
    pub binaries: BTreeMap<String, String>,
    /// A project of several servers: the folder of the server meant
    /// (`servers/scoring`); its `shared:` folders are files of the draft.
    #[serde(default)]
    pub server: Option<String>,
    /// Only the streams of this role (`roles:` of `server.yaml`) and what
    /// they use, in every call on the draft.
    #[serde(default)]
    pub role: Option<String>,
}

/// Numbers the temporary folders: the clock may repeat within a
/// microsecond, the count does not.
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The draft on disk; the directory goes away with it.
pub struct Written(PathBuf);

impl Written {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Draft {
    /// The digest of every file with its path and kind, after `context`
    /// (what else the loaded draft depends on): equal drafts, equal digest.
    pub fn digest(&self, context: &str) -> String {
        let text = (self.files.iter()).map(|(p, c)| (format!("\0text\0{p}\0{}\0", c.len()), c));
        let binary =
            (self.binaries.iter()).map(|(p, c)| (format!("\0binary\0{p}\0{}\0", c.len()), c));
        let framed: Vec<(String, &String)> = text.chain(binary).collect();
        let parts =
            (framed.iter()).flat_map(|(head, content)| [head.as_bytes(), content.as_bytes()]);
        decyra_sdk::sha256_hex_of(std::iter::once(context.as_bytes()).chain(parts))
    }

    /// What the draft's bundle depends on besides its files: the server
    /// folder and the role.
    pub fn selection(&self) -> String {
        let (server, role) = (self.server.as_deref(), self.role.as_deref());
        format!(
            "\0{}\0{}",
            server.unwrap_or_default(),
            role.unwrap_or_default()
        )
    }

    /// The solution in the written draft: the draft, or its `server`
    /// folder, whose shared folders must lie inside the draft too.
    pub fn root(&self, written: &Path) -> Result<PathBuf> {
        let Some(server) = &self.server else {
            return Ok(written.to_path_buf());
        };
        inside(server)?;
        let root = written.join(server);
        let fence = written.canonicalize()?;
        let outside = (decyra_authoring::shared_folders(&root).into_iter())
            .find(|dir| !dir.canonicalize().is_ok_and(|d| d.starts_with(&fence)));
        if let Some(dir) = outside {
            let shown = dir
                .strip_prefix(&root)
                .unwrap_or(&dir)
                .display()
                .to_string();
            let message =
                format!("shared folder '{shown}' of '{server}' is not a folder of the draft");
            let params = json!({"server": server, "shared": shown});
            return Err(Coded::new("workbench.draft.sharedOutside", params, message).into());
        }
        Ok(root)
    }

    pub fn write(&self, under: &Path) -> Result<Written> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = Written(under.join(format!("draft-{nanos}-{n}-{}", std::process::id())));
        for (path, text) in &self.files {
            put(dir.path(), path, text.as_bytes())?;
        }
        for (path, data) in &self.binaries {
            let bytes = (base64::engine::general_purpose::STANDARD.decode(data)).map_err(|_| {
                let message = format!("{path}: not base64");
                Coded::new("workbench.draft.notBase64", json!({"path": path}), message)
            })?;
            put(dir.path(), path, &bytes)?;
        }
        Ok(dir)
    }
}

/// A path that is relative and stays inside the draft.
fn inside(relative: &str) -> Result<()> {
    let inside = Path::new(relative)
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    if !inside || relative.is_empty() {
        let message = format!("path '{relative}' must be relative and stay inside the bundle");
        let params = json!({"path": relative});
        return Err(Coded::new("workbench.draft.pathOutside", params, message).into());
    }
    Ok(())
}

/// Writes `bytes` at `relative`, which must stay inside `dir`.
fn put(dir: &Path, relative: &str, bytes: &[u8]) -> Result<()> {
    inside(relative)?;
    let target = dir.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, bytes).with_context(|| format!("write {relative}"))
}
