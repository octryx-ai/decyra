//! `decyra artifacts push`: moves the large files of a bundle into the
//! store and puts pointers in their place, in the bundle itself or in a
//! converted copy. YAML resources stay readable and existing pointers stay
//! as they are, so running it again changes nothing.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use decyra_model::Pointer;
use sha2::{Digest, Sha256};

use crate::store::Store;

/// One file now behind a pointer.
pub struct Converted {
    pub path: String,
    pub pointer: Pointer,
    /// `false` when the store held the object already.
    pub uploaded: bool,
}

/// Files of `root` larger than `threshold` bytes go to `store`; pointers
/// replace them in `root`, or a copy of the bundle is written to `out`.
pub async fn push(
    store: &Store,
    root: &Path,
    threshold: u64,
    out: Option<&Path>,
) -> Result<Vec<Converted>, String> {
    let files = decyra_model::file_sizes(root).map_err(|e| e.to_string())?;
    if let Some(out) = out {
        empty_target(out)?;
    }
    let mut converted = Vec::new();
    for (path, len) in files {
        let from = root.join(&path);
        let to = out.map_or_else(|| from.clone(), |out| out.join(&path));
        if len <= threshold || is_yaml(&path) || is_pointer(&from, len)? {
            if out.is_some() {
                copy(&from, &to)?;
            }
            continue;
        }
        let pointer = pointer_of(from.clone()).await?;
        let uploaded = !store.contains(&pointer.sha256).await?;
        if uploaded {
            store.put(&pointer.sha256, &from).await?;
        }
        replace(&to, &pointer.text())?;
        converted.push(Converted {
            path,
            pointer,
            uploaded,
        });
    }
    Ok(converted)
}

fn empty_target(out: &Path) -> Result<(), String> {
    let used = std::fs::read_dir(out).is_ok_and(|mut entries| entries.next().is_some());
    if used {
        return Err(format!(
            "{}: the target folder must be empty",
            out.display()
        ));
    }
    Ok(())
}

fn is_yaml(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
}

fn is_pointer(file: &Path, len: u64) -> Result<bool, String> {
    if len >= decyra_model::pointer::MAX_POINTER_BYTES {
        return Ok(false);
    }
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(Pointer::detect(&bytes).is_some())
}

async fn pointer_of(file: PathBuf) -> Result<Pointer, String> {
    tokio::task::spawn_blocking(move || {
        let mut reader =
            std::fs::File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let (mut sha, mut size) = (Sha256::new(), 0_u64);
        let mut buffer = vec![0; 1 << 16];
        loop {
            let n = reader
                .read(&mut buffer)
                .map_err(|e| format!("{}: {e}", file.display()))?;
            if n == 0 {
                break;
            }
            sha.update(&buffer[..n]);
            size += n as u64;
        }
        Ok(Pointer {
            sha256: crate::hex(&sha.finalize()),
            size,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", to.display()))
}

/// Writes `text` at `to` through a temporary file, so a file is either the
/// old content or the whole pointer.
fn replace(to: &Path, text: &str) -> Result<(), String> {
    let parent = to.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let temp = parent.join(format!(".decyra-pointer-{}", crate::unique()));
    std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, to).map_err(|e| format!("{}: {e}", to.display()))
}
