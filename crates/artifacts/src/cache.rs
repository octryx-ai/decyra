//! The local cache: objects by SHA-256 below `sha256/`, partly written ones
//! in `tmp/`, and `lock`. Every object is written to `tmp/`, checked, synced
//! and renamed into place, so readers never see a partial one and two
//! writers of the same object are harmless. A shared lock (`flock`) is held
//! while objects are fetched and read; collection takes it exclusively and
//! gives up at once when someone holds it, also another process on a shared
//! volume. Objects no one names stay up to `max_bytes`, the least recently
//! used (by modification time, renewed on every use) going first.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use decyra_model::Pointer;
use sha2::{Digest, Sha256};

use crate::store::{Fetch, Sink, object};

#[derive(Clone)]
pub(crate) struct Cache {
    root: PathBuf,
    max_bytes: u64,
}

/// Holds the cache open for reading: nothing is collected meanwhile.
pub struct Lease {
    _file: File,
}

/// The cache, locked for collection.
pub struct Exclusive<'a> {
    cache: &'a Cache,
    _file: File,
}

/// What a collection removed and what stays.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Collected {
    pub removed: usize,
    pub removed_bytes: u64,
    pub files: usize,
    pub bytes: u64,
}

impl Cache {
    pub fn new(root: PathBuf, max_bytes: u64) -> Self {
        Self { root, max_bytes }
    }

    fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    fn lock_file(&self) -> io::Result<File> {
        std::fs::create_dir_all(self.root.join("sha256"))?;
        std::fs::create_dir_all(self.tmp())?;
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("lock"))
    }

    /// Blocks while a collection runs.
    pub fn shared(&self) -> io::Result<Lease> {
        let file = self.lock_file()?;
        file.lock_shared()?;
        Ok(Lease { _file: file })
    }

    /// `None` while anyone holds a lease, and when nothing was ever cached
    /// here (a process without pointers creates no cache).
    pub fn exclusive(&self) -> io::Result<Option<Exclusive<'_>>> {
        if !self.root.join("lock").is_file() {
            return Ok(None);
        }
        let file = self.lock_file()?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Exclusive {
                cache: self,
                _file: file,
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Whether the object is cached; counts as a use.
    pub fn has(&self, sha256: &str) -> bool {
        let path = object(&self.root, sha256);
        let found = path.is_file();
        if found {
            used(&path);
        }
        found
    }

    /// A fresh temporary file for `pointer`'s object.
    pub async fn sink(&self, pointer: &Pointer) -> io::Result<(Sink, PathBuf)> {
        let temp = self
            .tmp()
            .join(format!("{}.{}", pointer.sha256, crate::unique()));
        let file = tokio::fs::File::create(&temp).await?;
        let sink = Sink {
            file,
            sha: Sha256::new(),
            written: 0,
            size: pointer.size,
        };
        Ok((sink, temp))
    }

    /// Moves a filled temporary file into place when it is the pointer's object.
    pub async fn finish(&self, sink: Sink, temp: &Path, pointer: &Pointer) -> Result<(), Fetch> {
        let actual = crate::hex(&sink.sha.finalize());
        if sink.written != pointer.size || actual != pointer.sha256 {
            return Err(Fetch::Mismatch(format!(
                "the store's object has {} bytes and SHA-256 {actual}",
                sink.written
            )));
        }
        let failed = |e: io::Error| Fetch::Failed(format!("cache: {e}"));
        sink.file.sync_all().await.map_err(failed)?;
        let target = object(&self.root, &pointer.sha256);
        tokio::fs::rename(temp, &target).await.map_err(failed)
    }

    /// The object's bytes, checked again; a damaged copy is removed so the
    /// next preparation fetches it anew.
    pub fn read(&self, pointer: &Pointer) -> Result<Vec<u8>, String> {
        let path = object(&self.root, &pointer.sha256);
        let bytes = std::fs::read(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => format!("{} is not in the local cache", pointer.short()),
            _ => format!("{}: {e}", path.display()),
        })?;
        if bytes.len() as u64 == pointer.size
            && crate::hex(&Sha256::digest(&bytes)) == pointer.sha256
        {
            used(&path);
            return Ok(bytes);
        }
        let _ = std::fs::remove_file(&path);
        Err(format!(
            "the cached copy of {} was damaged and is removed",
            pointer.short()
        ))
    }
}

/// Marks an object as just used; the order of eviction follows it.
fn used(path: &Path) {
    let now = std::time::SystemTime::now();
    if let Ok(file) = OpenOptions::new().append(true).open(path) {
        let _ = file.set_modified(now);
    }
}

impl Exclusive<'_> {
    /// Removes every temporary file, and every object not in `keep` beyond
    /// the cache's size bound, least recently used first.
    pub fn collect(&self, keep: &BTreeSet<String>) -> io::Result<Collected> {
        for entry in std::fs::read_dir(self.cache.tmp())? {
            let _ = std::fs::remove_file(entry?.path());
        }
        let mut collected = Collected::default();
        let mut others = Vec::new();
        for entry in std::fs::read_dir(self.cache.root.join("sha256"))? {
            let entry = entry?;
            let meta = entry.metadata().ok();
            let len = meta.as_ref().map_or(0, std::fs::Metadata::len);
            if keep.contains(entry.file_name().to_string_lossy().as_ref()) {
                collected.files += 1;
                collected.bytes += len;
            } else {
                let at = meta.and_then(|m| m.modified().ok());
                others.push((at, len, entry.path()));
            }
        }
        // Most recently used first; those stay while the bound allows.
        others.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (_, len, path) in others {
            if collected.bytes + len <= self.cache.max_bytes {
                collected.files += 1;
                collected.bytes += len;
            } else if std::fs::remove_file(path).is_ok() {
                collected.removed += 1;
                collected.removed_bytes += len;
            }
        }
        Ok(collected)
    }
}
