//! The open files of one writer, one per directory, and their rolling.
//! Runs on a blocking thread (`spawn_blocking`): plain `std::fs` writes,
//! gzip or zstd in between. A file closes when it reaches `rollBytes`
//! (bytes on disk; a compressor holds back up to its buffer) or when the
//! clock leaves its `rollSeconds` window (aligned to UTC, e.g. every full
//! 5 minutes), whichever comes first.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use decyra_sdk::ops;

use crate::writer::Plan;

/// How a file is compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    None,
    Gzip,
    Zstd,
}

/// Counts the bytes that reach the file.
struct Counting {
    file: BufWriter<File>,
    bytes: u64,
}

impl Write for Counting {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

enum Encoder {
    Plain(Counting),
    Gzip(flate2::write::GzEncoder<Counting>),
    Zstd(zstd::Encoder<'static, Counting>),
}

impl Encoder {
    fn new(file: File, compression: Compression) -> std::io::Result<Self> {
        let counting = Counting {
            file: BufWriter::with_capacity(1 << 16, file),
            bytes: 0,
        };
        Ok(match compression {
            Compression::None => Self::Plain(counting),
            Compression::Gzip => Self::Gzip(flate2::write::GzEncoder::new(
                counting,
                flate2::Compression::default(),
            )),
            Compression::Zstd => Self::Zstd(zstd::Encoder::new(counting, 3)?),
        })
    }

    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Plain(out) => out.write_all(bytes),
            Self::Gzip(out) => out.write_all(bytes),
            Self::Zstd(out) => out.write_all(bytes),
        }
    }

    fn bytes(&self) -> u64 {
        match self {
            Self::Plain(out) => out.bytes,
            Self::Gzip(out) => out.get_ref().bytes,
            Self::Zstd(out) => out.get_ref().bytes,
        }
    }

    /// Ends the compressed stream and syncs the file to disk.
    fn finish(self) -> std::io::Result<()> {
        let counting = match self {
            Self::Plain(out) => out,
            Self::Gzip(out) => out.finish()?,
            Self::Zstd(out) => out.finish()?,
        };
        let file = counting
            .file
            .into_inner()
            .map_err(std::io::IntoInnerError::into_error)?;
        file.sync_all()
    }
}

struct Open {
    directory: String,
    relative: String,
    temporary: PathBuf,
    out: Encoder,
    opened_ms: i64,
    records: u64,
}

/// A closed staging file still to upload.
pub struct Closed {
    pub staging: PathBuf,
    pub relative: String,
    pub records: u64,
}

pub struct Files {
    plan: Arc<Plan>,
    /// Few at a time (`maxOpenFiles`); oldest first.
    open: Vec<Open>,
    random: String,
    sequence: u64,
}

impl Files {
    pub fn new(plan: Arc<Plan>) -> Self {
        Self {
            plan,
            open: Vec::new(),
            random: format!("{:012x}", fastrand::u64(..) >> 16),
            sequence: 0,
        }
    }

    /// Appends `lines` (`records` records) to the file of `directory`.
    pub fn write(&mut self, directory: &str, lines: &[u8], records: u64, now: i64) -> Vec<Closed> {
        let mut closed = self.roll(now);
        let index = match self.open.iter().position(|f| f.directory == directory) {
            Some(index) => index,
            None => match self.open_file(directory, now, &mut closed) {
                Ok(index) => index,
                Err(why) => {
                    self.failed(records, "open", &why);
                    return closed;
                }
            },
        };
        let started = Instant::now();
        let file = &mut self.open[index];
        match file.out.write_all(lines) {
            Ok(()) => {
                file.records += records;
                ops::record_call(&self.plan.datasource, "write", started, None);
                let full = (self.plan.roll_bytes).is_some_and(|max| file.out.bytes() >= max);
                if full {
                    let file = self.open.remove(index);
                    closed.extend(self.close(file));
                }
            }
            Err(why) => {
                ops::record_call(&self.plan.datasource, "write", started, Some("io"));
                let file = self.open.remove(index);
                let _ = std::fs::remove_file(&file.temporary);
                self.failed(file.records + records, "write", &why);
            }
        }
        closed
    }

    /// Closes every file whose time window has passed.
    pub fn roll(&mut self, now: i64) -> Vec<Closed> {
        let Some(window) = self.plan.roll_millis else {
            return Vec::new();
        };
        let due = |f: &Open| f.opened_ms.div_euclid(window) != now.div_euclid(window);
        let (old, keep) = std::mem::take(&mut self.open).into_iter().partition(due);
        self.open = keep;
        old.into_iter().filter_map(|f| self.close(f)).collect()
    }

    pub fn close_all(&mut self) -> Vec<Closed> {
        let all = std::mem::take(&mut self.open);
        all.into_iter().filter_map(|f| self.close(f)).collect()
    }

    fn open_file(
        &mut self,
        directory: &str,
        now: i64,
        closed: &mut Vec<Closed>,
    ) -> std::io::Result<usize> {
        if self.open.len() >= self.plan.max_open {
            let oldest = self.open.remove(0);
            closed.extend(self.close(oldest));
        }
        self.sequence += 1;
        let unique = format!("{}-{:06}", self.random, self.sequence);
        let name = self.plan.name.render(now, &unique);
        let relative = if directory.is_empty() {
            name
        } else {
            format!("{directory}/{name}")
        };
        let temporary = self.plan.target.temporary(&relative, &unique);
        if let Some(parent) = temporary.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = Encoder::new(File::create(&temporary)?, self.plan.compression)?;
        out.write_all(&self.plan.header)?;
        self.open.push(Open {
            directory: directory.to_owned(),
            relative,
            temporary,
            out,
            opened_ms: now,
            records: 0,
        });
        Ok(self.open.len() - 1)
    }

    /// Finishes `file`; a staging file to upload comes back.
    fn close(&self, file: Open) -> Option<Closed> {
        let started = Instant::now();
        let target = &self.plan.target;
        let done = (file.out.finish())
            .and_then(|()| target.commit(&file.temporary, &file.relative))
            .and_then(|()| target.ready(&file.temporary, &file.relative));
        let error = done.as_ref().err().map(|_| "io");
        ops::record_call(&self.plan.datasource, "close", started, error);
        let staging = match done {
            Ok(staging) => staging,
            Err(why) => {
                let _ = std::fs::remove_file(&file.temporary);
                self.failed(file.records, "close", &why);
                return None;
            }
        };
        target.uploads().then_some(Closed {
            staging,
            relative: file.relative,
            records: file.records,
        })
    }

    fn failed(&self, records: u64, step: &str, why: &std::io::Error) {
        let datasource = &self.plan.datasource;
        ops::count_dropped(datasource, "failed", records);
        tracing::error!(datasource, step, records, error = %why, "records not written");
    }
}
