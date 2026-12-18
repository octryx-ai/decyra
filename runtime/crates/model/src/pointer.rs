//! Large files kept outside the bundle. A pointer file stands at the path of
//! the file it replaces and names its content by SHA-256 and size, in the
//! Git LFS pointer format (spec v1): three sorted lines, under 1024 bytes.
//! Where the bytes are stored is configuration of the installation, never
//! of the bundle; the bundle digest covers the pointer, so a release stays
//! immutable. Loading replaces each pointer with the bytes it names.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// The first line of every pointer file.
pub const POINTER_VERSION: &str = "version https://git-lfs.github.com/spec/v1";
/// Pointer files are smaller than this.
pub const MAX_POINTER_BYTES: u64 = 1024;

/// The content a pointer file stands for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pointer {
    /// Lower-case hex SHA-256 of the content.
    pub sha256: String,
    /// Size of the content in bytes.
    pub size: u64,
}

impl Pointer {
    /// `None` when `bytes` are no pointer file; otherwise the pointer, or
    /// why a file that starts like one is not a valid one.
    pub fn detect(bytes: &[u8]) -> Option<Result<Self, String>> {
        let small = (bytes.len() as u64) < MAX_POINTER_BYTES;
        let head = format!("{POINTER_VERSION}\n");
        (small && bytes.starts_with(head.as_bytes())).then(|| Self::parse(&bytes[head.len()..]))
    }

    fn parse(rest: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(rest).map_err(|_| "pointer: not UTF-8".to_owned())?;
        let lines: Vec<&str> = text.split_terminator('\n').collect();
        let [oid, size] = lines.as_slice() else {
            return Err("pointer: expected exactly the lines 'oid' and 'size'".into());
        };
        let sha256 = oid
            .strip_prefix("oid sha256:")
            .filter(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .ok_or("pointer: 'oid sha256:<64 lower-case hex>' expected")?;
        let size = size
            .strip_prefix("size ")
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse().ok())
            .ok_or("pointer: 'size <bytes>' expected")?;
        if !text.ends_with('\n') {
            return Err("pointer: the last line must end with a newline".into());
        }
        Ok(Self {
            sha256: sha256.to_owned(),
            size,
        })
    }

    /// The pointer file for content with this digest and size.
    pub fn text(&self) -> String {
        format!(
            "{POINTER_VERSION}\noid sha256:{}\nsize {}\n",
            self.sha256, self.size
        )
    }

    /// `sha256:<first 12 hex>`, for messages.
    pub fn short(&self) -> String {
        format!("sha256:{}", &self.sha256[..12])
    }
}

/// Turns a pointer into the bytes it stands for while a bundle loads.
pub trait Resolve {
    /// The content; it must have the pointer's size and SHA-256.
    fn bytes(&self, pointer: &Pointer) -> Result<Vec<u8>, String>;

    /// The largest a compressed file may unpack to (`crate::inflate`).
    fn max_inflated_bytes(&self) -> u64 {
        crate::inflate::DEFAULT_MAX_INFLATED_BYTES
    }
}

/// No store: a bundle with pointers cannot load.
pub struct NoStore;

impl Resolve for NoStore {
    fn bytes(&self, pointer: &Pointer) -> Result<Vec<u8>, String> {
        Err(format!(
            "points to {} in an artifact store, but none is configured",
            pointer.short()
        ))
    }
}

/// The valid pointers below `root` by bundle path; reads only files small
/// enough to be one. Dot entries are skipped as in loading.
pub fn pointers_dir(root: &Path) -> io::Result<BTreeMap<String, Pointer>> {
    let mut found = BTreeMap::new();
    for (path, len) in crate::stamp::file_sizes(root)? {
        if len >= MAX_POINTER_BYTES {
            continue;
        }
        let file = root.join(&path);
        let bytes = std::fs::read(&file).map_err(|e| crate::load::at(&file, &e))?;
        if let Some(Ok(pointer)) = Pointer::detect(&bytes) {
            found.insert(path, pointer);
        }
    }
    Ok(found)
}
