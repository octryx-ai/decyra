//! Where finished files go: a directory (written next to the final name
//! under a hidden temporary name, then renamed, so a reader never sees a
//! half-written file) or an S3 prefix (written into a local staging
//! directory, uploaded once closed, then removed there). The S3 client is
//! the platform's (`decyra_aws`): credentials from the default chain.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aws_sdk_s3::error::DisplayErrorContext;
use aws_sdk_s3::primitives::ByteStream;
use decyra_sdk::ops;

use crate::path;

/// Below staging: closed files waiting for their upload, at their key.
const READY: &str = "ready";

/// Uploads of one closed file: the first try and two more.
const UPLOAD_PAUSES: [Duration; 2] = [Duration::from_millis(200), Duration::from_secs(1)];

pub enum Target {
    Dir(PathBuf),
    S3(Bucket),
}

pub struct Bucket {
    pub client: aws_sdk_s3::Client,
    pub name: String,
    /// Without slashes at either end; may be empty.
    pub prefix: String,
    /// Files being written, before their upload.
    pub staging: PathBuf,
}

impl Target {
    /// The file a new file is written into until it is closed.
    pub fn temporary(&self, relative: &str, unique: &str) -> PathBuf {
        match self {
            Self::Dir(base) => base.join(path::temporary(relative)),
            Self::S3(bucket) => bucket.staging.join(format!(".{unique}.tmp")),
        }
    }

    /// Whether a closed file still has to be uploaded (`Target::upload`).
    pub fn uploads(&self) -> bool {
        matches!(self, Self::S3(_))
    }

    /// Moves a complete, synced staging file to `ready/<relative>`: from
    /// there it is uploaded, also by the next process if this one stops
    /// first (`Target::resume`). Its path names its key.
    pub fn ready(&self, temporary: &Path, relative: &str) -> std::io::Result<PathBuf> {
        let Self::S3(bucket) = self else {
            return Ok(temporary.to_owned());
        };
        let ready = bucket.staging.join(READY).join(relative);
        let parent = ready.parent().unwrap_or(&bucket.staging);
        std::fs::create_dir_all(parent)?;
        std::fs::rename(temporary, &ready)?;
        std::fs::File::open(parent)?.sync_all()?;
        Ok(ready)
    }

    /// Uploads the complete files an earlier process left in staging
    /// (`ready/`); a file still being written then (`.<unique>.tmp`) is
    /// incomplete and stays, named in the log.
    pub async fn resume(&self, datasource: &str) {
        let Self::S3(bucket) = self else {
            return;
        };
        let (staging, ready) = (bucket.staging.clone(), bucket.staging.join(READY));
        let found = tokio::task::spawn_blocking(move || {
            let mut files = Vec::new();
            path::walk(&ready, &ready, &mut files);
            let partial = std::fs::read_dir(&staging)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
                .count();
            (files, partial)
        })
        .await
        .unwrap_or_default();
        let (files, partial) = found;
        if partial > 0 {
            tracing::warn!(datasource, files = partial, staging = %bucket.staging.display(),
                "incomplete files of an earlier process stay in staging");
        }
        for (file, relative) in files {
            tracing::info!(datasource, file = %file.display(), "uploading a file an earlier process closed");
            self.upload(datasource, &file, &relative).await;
        }
    }

    /// Makes a complete, synced file visible under its final name (a
    /// directory); nothing for S3, whose files are uploaded instead.
    pub fn commit(&self, temporary: &Path, relative: &str) -> std::io::Result<()> {
        let Self::Dir(base) = self else {
            return Ok(());
        };
        let target = base.join(relative);
        std::fs::rename(temporary, &target)?;
        // The rename itself survives a crash only once the directory is synced.
        if let Some(parent) = target.parent() {
            std::fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }

    /// Uploads a closed staging file as `relative` below the prefix and
    /// removes it; a file that fails three times stays in staging.
    pub async fn upload(&self, datasource: &str, staging: &Path, relative: &str) -> bool {
        let Self::S3(bucket) = self else {
            return true;
        };
        let key = bucket.key(relative);
        let mut pauses = UPLOAD_PAUSES.iter();
        loop {
            let started = Instant::now();
            match bucket.put(staging, &key).await {
                Ok(()) => {
                    ops::record_call(datasource, "upload", started, None);
                    let _ = tokio::task::spawn_blocking({
                        let staging = staging.to_owned();
                        move || std::fs::remove_file(staging)
                    })
                    .await;
                    return true;
                }
                Err(why) => {
                    ops::record_call(datasource, "upload", started, Some("error"));
                    let Some(pause) = pauses.next() else {
                        tracing::error!(datasource, key, file = %staging.display(), error = why,
                            "file not uploaded, it stays in staging");
                        return false;
                    };
                    tokio::time::sleep(*pause).await;
                }
            }
        }
    }
}

impl Bucket {
    fn key(&self, relative: &str) -> String {
        if self.prefix.is_empty() {
            relative.to_owned()
        } else {
            format!("{}/{relative}", self.prefix)
        }
    }

    async fn put(&self, staging: &Path, key: &str) -> Result<(), String> {
        let body = ByteStream::from_path(staging)
            .await
            .map_err(|e| e.to_string())?;
        let request = self.client.put_object().bucket(&self.name).key(key);
        request
            .body(body)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| DisplayErrorContext(&e).to_string())
    }
}
