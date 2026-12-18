//! `file_write`: encodes the step's records (JSON Lines or CSV) and queues
//! them for the background writer of the step (`writer.rs`); the step
//! returns without waiting for the disk or S3. The writer starts with the
//! first records, so a revision that is only checked opens nothing.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::encode::Format;
use crate::open::Compression;
use crate::path::{self, NameTemplate};
use crate::target::Target;
use crate::writer::{Entry, Plan, SystemClock, Writer};

/// S3 takes at most 5 GiB in one upload.
const S3_MAX_BYTES: u64 = 5 << 30;
/// How often idle files are checked against their time window.
const CHECK_EVERY: Duration = Duration::from_secs(1);

pub struct FileWriteType;

#[derive(Debug, Default, Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum FormatName {
    #[default]
    Jsonl,
    Csv,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum CompressionName {
    #[default]
    None,
    Gzip,
    Zstd,
}

/// What a full queue does with a step's records.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum OnFull {
    /// The step fails.
    #[default]
    Fail,
    /// The records are dropped and counted; the step goes on.
    Drop,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileWriteConfig {
    /// A datasource of type `files`.
    datasource_ref: String,
    /// One record (an object) or a list of records.
    records: Value,
    /// `jsonl` (one JSON object per line, the default) or `csv`.
    #[serde(default)]
    format: FormatName,
    /// CSV: the columns, in order; a record's other fields are left out.
    columns: Option<Vec<String>>,
    /// CSV: the column names as the first line of every file (default true).
    header: Option<bool>,
    /// A directory below the base, e.g. `"tenant=${meta.tenant}"`.
    directory: Option<String>,
    /// The file's path below `directory`, with `{yyyy}`, `{MM}`, `{dd}`,
    /// `{HH}`, `{mm}`, `{ss}` (UTC, when the file opens) and `{unique}`.
    name: String,
    /// `none` (the default), `gzip` or `zstd`.
    #[serde(default)]
    compression: CompressionName,
    /// A file closes once it holds this many bytes.
    roll_bytes: Option<u64>,
    /// A file closes when its window of this many seconds ends (UTC).
    roll_seconds: Option<u64>,
    /// Steps waiting for the writer, each with all its records.
    #[serde(default = "default_capacity")]
    queue_capacity: usize,
    /// A full queue: `fail` (the step fails, the default) or `drop` (the records are dropped and
    /// counted).
    #[serde(default)]
    on_full: OnFull,
    /// Files open at once (one per directory); the oldest closes first.
    #[serde(default = "default_open")]
    max_open_files: usize,
}

fn default_capacity() -> usize {
    10_000
}

fn default_open() -> usize {
    16
}

struct FileWrite {
    records: Template,
    format: Format,
    directory: Option<Template>,
    on_full: OnFull,
    capacity: usize,
    plan: Plan,
    writer: OnceLock<Arc<Writer>>,
}

impl NodeType for FileWriteType {
    fn kind(&self) -> &'static str {
        "file_write"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FileWriteConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: FileWriteConfig = parse_config(config)?;
        let name = &config.datasource_ref;
        let target = (cx.connection(name)?.native::<Target>())
            .ok_or_else(|| format!("datasource '{name}' is not of type files"))?;
        check_limits(&config, &target)?;
        let format = format(&config)?;
        let directory = match &config.directory {
            Some(text) if !text.contains("${") => {
                path::relative(text, "directory")?;
                Some(cx.template(&Value::String(text.clone()))?)
            }
            Some(text) => Some(cx.template(&Value::String(text.clone()))?),
            None => None,
        };
        let plan = Plan {
            datasource: name.clone(),
            target,
            name: NameTemplate::parse(&config.name)?,
            header: format.header(),
            compression: compression(config.compression),
            roll_bytes: config.roll_bytes,
            roll_millis: (config.roll_seconds)
                .map(|s| i64::try_from(s.saturating_mul(1000)).unwrap_or(i64::MAX)),
            max_open: config.max_open_files,
        };
        Ok(Box::new(FileWrite {
            records: cx.template(&config.records)?,
            format,
            directory,
            on_full: config.on_full,
            capacity: config.queue_capacity,
            plan,
            writer: OnceLock::new(),
        }))
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        vec![
            Variable::new("records", "integer"),
            Variable::new("dropped", "integer"),
        ]
    }
}

fn check_limits(config: &FileWriteConfig, target: &Target) -> Result<(), String> {
    if config.roll_bytes.is_none() && config.roll_seconds.is_none() {
        return Err("give rollBytes, rollSeconds or both: a file must close some time".into());
    }
    if config.roll_bytes == Some(0) || config.roll_seconds == Some(0) {
        return Err("rollBytes and rollSeconds must be at least 1".into());
    }
    if config.roll_seconds.is_some_and(|s| s > 7 * 86_400) {
        return Err("rollSeconds: at most 604800 (7 days)".into());
    }
    let s3 = matches!(target, Target::S3(_));
    if s3 && config.roll_bytes.is_none_or(|b| b > S3_MAX_BYTES) {
        return Err("an s3:// datasource needs rollBytes of at most 5 GiB (one upload)".into());
    }
    if !(1..=1_000_000).contains(&config.queue_capacity) {
        return Err("queueCapacity: 1 to 1000000".into());
    }
    if !(1..=1024).contains(&config.max_open_files) {
        return Err("maxOpenFiles: 1 to 1024".into());
    }
    Ok(())
}

fn format(config: &FileWriteConfig) -> Result<Format, String> {
    match (config.format, &config.columns) {
        (FormatName::Jsonl, None) if config.header.is_none() => Ok(Format::JsonLines),
        (FormatName::Jsonl, _) => Err("columns and header are for format: csv".into()),
        (FormatName::Csv, Some(columns)) if !columns.is_empty() => Ok(Format::Csv {
            columns: columns.clone(),
            header: config.header.unwrap_or(true),
        }),
        (FormatName::Csv, _) => Err("format csv needs columns (a non-empty list)".into()),
    }
}

fn compression(name: CompressionName) -> Compression {
    match name {
        CompressionName::None => Compression::None,
        CompressionName::Gzip => Compression::Gzip,
        CompressionName::Zstd => Compression::Zstd,
    }
}

/// `{records: n}` once queued; with `onFull: drop` and a full queue
/// `{records: 0, dropped: n}`.
#[async_trait]
impl Node for FileWrite {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let mut lines = Vec::new();
        let count = self
            .format
            .encode(&ev.template(&self.records)?, &mut lines)?;
        if count == 0 {
            return Ok(json!({"records": 0}));
        }
        let directory = match &self.directory {
            Some(template) => directory(ev.template(template)?)?,
            None => String::new(),
        };
        let records = count as u64;
        let entry = Entry {
            directory,
            lines,
            records,
        };
        match (self.writer().push(entry), self.on_full) {
            (Ok(()), _) => Ok(json!({"records": count})),
            (Err(_), OnFull::Drop) => Ok(json!({"records": 0, "dropped": count})),
            (Err(_), OnFull::Fail) => Err(format!(
                "file queue of '{}' is full ({} steps waiting)",
                self.plan.datasource, self.capacity
            )),
        }
    }
}

impl FileWrite {
    fn writer(&self) -> &Writer {
        self.writer.get_or_init(|| {
            let clock = Arc::new(SystemClock);
            Writer::start(self.plan.clone(), self.capacity, CHECK_EVERY, clock)
        })
    }
}

/// The directory a step's value names: a non-empty relative path.
fn directory(value: Value) -> Result<String, String> {
    let text = match value {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        other => return Err(format!("directory must be a text, got {other}")),
    };
    path::relative(&text, "directory")?;
    Ok(text)
}
