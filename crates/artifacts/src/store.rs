//! Where artifacts are kept: an S3 bucket (with an optional key prefix) or
//! a directory. Objects are addressed by content: `<prefix>/sha256/<hex>`.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The store of an installation: `s3://bucket[/prefix]` or `file:///dir`
/// (a plain absolute path also names a directory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreSettings {
    pub location: String,
    /// S3 region; else the AWS default chain.
    pub region: Option<String>,
    /// S3-compatible endpoint (path style); else AWS.
    pub endpoint: Option<String>,
}

pub enum Store {
    Dir(PathBuf),
    #[cfg(feature = "s3")]
    S3(crate::s3::Bucket),
}

/// Why an object could not be read.
pub(crate) enum Fetch {
    Missing,
    /// Content or size differ from the pointer.
    Mismatch(String),
    Failed(String),
}

impl Store {
    pub async fn open(settings: &StoreSettings) -> Result<Self, String> {
        let location = settings.location.trim();
        if let Some(rest) = location.strip_prefix("s3://") {
            return Self::s3(rest, settings).await;
        }
        let dir = location.strip_prefix("file://").unwrap_or(location);
        if Path::new(dir).is_absolute() {
            return Ok(Self::Dir(PathBuf::from(dir)));
        }
        Err(format!(
            "artifact store '{location}': s3://bucket[/prefix] or file:///dir expected"
        ))
    }

    #[cfg(feature = "s3")]
    async fn s3(rest: &str, settings: &StoreSettings) -> Result<Self, String> {
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty() {
            return Err("artifact store: s3:// needs a bucket".into());
        }
        let bucket = crate::s3::Bucket::open(bucket, prefix, settings).await;
        Ok(Self::S3(bucket))
    }

    #[cfg(not(feature = "s3"))]
    async fn s3(_: &str, _: &StoreSettings) -> Result<Self, String> {
        Err("artifact store: this build has no S3 support".into())
    }

    /// Whether the store holds the object with this SHA-256.
    pub async fn contains(&self, sha256: &str) -> Result<bool, String> {
        match self {
            Self::Dir(dir) => Ok(tokio::fs::try_exists(object(dir, sha256))
                .await
                .map_err(|e| e.to_string())?),
            #[cfg(feature = "s3")]
            Self::S3(bucket) => bucket.contains(sha256).await,
        }
    }

    /// Stores the file at `from` as the object with this SHA-256.
    pub async fn put(&self, sha256: &str, from: &Path) -> Result<(), String> {
        match self {
            Self::Dir(dir) => put_dir(dir, sha256, from).await.map_err(|e| e.to_string()),
            #[cfg(feature = "s3")]
            Self::S3(bucket) => bucket.put(sha256, from).await,
        }
    }

    pub(crate) async fn read(&self, sha256: &str, sink: &mut Sink) -> Result<(), Fetch> {
        match self {
            Self::Dir(dir) => read_dir(dir, sha256, sink).await,
            #[cfg(feature = "s3")]
            Self::S3(bucket) => bucket.read(sha256, sink).await,
        }
    }
}

/// `sha256/<hex>` below a store directory or key prefix.
pub(crate) fn object(dir: &Path, sha256: &str) -> PathBuf {
    dir.join("sha256").join(sha256)
}

async fn read_dir(dir: &Path, sha256: &str, sink: &mut Sink) -> Result<(), Fetch> {
    let mut file = match tokio::fs::File::open(object(dir, sha256)).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Fetch::Missing),
        Err(e) => return Err(Fetch::Failed(e.to_string())),
    };
    let mut buffer = vec![0; 1 << 16];
    loop {
        let n = file
            .read(&mut buffer)
            .await
            .map_err(|e| Fetch::Failed(e.to_string()))?;
        if n == 0 {
            return Ok(());
        }
        sink.push(&buffer[..n]).await?;
    }
}

async fn put_dir(dir: &Path, sha256: &str, from: &Path) -> std::io::Result<()> {
    let target = object(dir, sha256);
    if tokio::fs::try_exists(&target).await? {
        return Ok(());
    }
    let parent = target.parent().unwrap_or(dir);
    tokio::fs::create_dir_all(parent).await?;
    let temp = parent.join(format!(".{sha256}.{}", crate::unique()));
    tokio::fs::copy(from, &temp).await?;
    tokio::fs::rename(&temp, &target).await
}

/// A temporary file being filled with an object: hashed and bounded by the
/// size the pointer names, so a wrong object stops early.
pub(crate) struct Sink {
    pub file: tokio::fs::File,
    pub sha: Sha256,
    pub written: u64,
    pub size: u64,
}

impl Sink {
    pub async fn push(&mut self, chunk: &[u8]) -> Result<(), Fetch> {
        self.written += chunk.len() as u64;
        if self.written > self.size {
            return Err(Fetch::Mismatch(format!(
                "the store's object is larger than {} bytes",
                self.size
            )));
        }
        self.sha.update(chunk);
        self.file
            .write_all(chunk)
            .await
            .map_err(|e| Fetch::Failed(format!("cache: {e}")))
    }
}
