//! Module `files`: datasource `files` (a base directory or an S3 prefix)
//! and node `file_write`, which appends records to rolled JSON Lines or
//! CSV files off the request path. Every file lies below the base: paths
//! from the bundle and from data are plain relative segments (`path`).

pub mod encode;
mod node;
pub mod open;
pub mod path;
pub mod target;
pub mod writer;

use std::path::PathBuf;
use std::sync::Arc;

use decyra_sdk::{Config, ConnectCx, Connection, DatasourceType, Registry, async_trait};
use serde::Deserialize;
use serde_json::Value;

use crate::target::{Bucket, Target};

decyra_sdk::register!("files", register);

fn register(registry: &mut Registry) {
    registry.datasource(FilesType);
    registry.node(node::FileWriteType);
}

struct FilesType;

/// Datasource config of type `files`; give each value as `${setting:…}`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FilesConfig {
    /// The base every file lies below: `file:///dir` (or an absolute
    /// path) or `s3://bucket[/prefix]`.
    location: String,
    /// S3 region; else the AWS default chain.
    region: Option<String>,
    /// S3-compatible endpoint (path style); else AWS.
    endpoint: Option<String>,
    /// Local directory for S3 files until their upload; else
    /// `<temp>/decyra-files/<datasource>`.
    staging: Option<String>,
}

#[async_trait]
impl DatasourceType for FilesType {
    fn kind(&self) -> &'static str {
        "files"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FilesConfig>()
    }

    /// Checks the config only; the first file creates directories.
    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: FilesConfig = decyra_sdk::parse_config(config)?;
        let target = Arc::new(open(&config, cx.datasource()).await?);
        resume_once(&target, cx.datasource());
        Ok(Connection {
            native: vec![target],
            ..Connection::default()
        })
    }
}

/// Uploads what an earlier process left in this staging directory, once per
/// process: a reload connects again, but its files are this process's own.
fn resume_once(target: &Arc<Target>, datasource: &str) {
    static SWEPT: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let Target::S3(bucket) = &**target else {
        return;
    };
    let mut swept = SWEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if swept.contains(&bucket.staging) {
        return;
    }
    swept.push(bucket.staging.clone());
    let (target, datasource) = (target.clone(), datasource.to_owned());
    tokio::spawn(async move { target.resume(&datasource).await });
}

async fn open(config: &FilesConfig, datasource: &str) -> Result<Target, String> {
    let location = config.location.trim();
    if let Some(rest) = location.strip_prefix("s3://") {
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty() {
            return Err("location: s3:// needs a bucket".into());
        }
        let staging = config.staging.as_ref().map_or_else(
            || std::env::temp_dir().join("decyra-files").join(datasource),
            PathBuf::from,
        );
        if !staging.is_absolute() {
            return Err("staging: an absolute path is expected".into());
        }
        let client = decyra_aws::s3(config.region.as_deref(), config.endpoint.as_deref()).await;
        return Ok(Target::S3(Bucket {
            client,
            name: bucket.to_owned(),
            prefix: prefix.trim_matches('/').to_owned(),
            staging,
        }));
    }
    if config.staging.is_some() {
        return Err("staging: only for an s3:// location".into());
    }
    let dir = location.strip_prefix("file://").unwrap_or(location);
    if !std::path::Path::new(dir).is_absolute() {
        return Err(format!(
            "location '{location}': s3://bucket[/prefix] or file:///dir expected"
        ));
    }
    Ok(Target::Dir(PathBuf::from(dir)))
}
