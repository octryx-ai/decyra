//! A generation of reference data and the source that keeps it current.
//! A newer generation replaces it only after it was fetched, matched its
//! digest, parsed and indexed; until then the last good one stays. Its
//! address and time indexes belong to it and go with it.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use arc_swap::ArcSwapOption;
use decyra_sdk::async_trait;
use maxminddb::Reader;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::fetch::{Fetched, Fetcher, Location, verified};
use crate::index::{IndexSpec, IpIndex};
use crate::pointer::{Entry, PointerDoc};
use crate::time::{TimeIndex, TimeIndexes};

/// The address indexes a datasource declares, by name.
pub type Indexes = BTreeMap<String, IndexSpec>;

/// The indexes every generation of a datasource gets.
#[derive(Clone, Default)]
pub struct Specs {
    pub indexes: Indexes,
    pub times: TimeIndexes,
    pub csv: crate::csv::CsvSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// A `MaxMind` database (`GeoIP`, ASN).
    Mmdb,
    /// A JSON document, e.g. exchange rates.
    Json,
    /// CSV rows (or a zip with one CSV file), e.g. currency lists; a JSON
    /// document after parsing (`csv.rs`).
    Csv,
}

pub enum Content {
    Mmdb(Reader<Vec<u8>>),
    Json(Value),
}

/// One generation: its content, the SHA-256 of its bytes and its indexes.
pub struct Reference {
    pub generation: String,
    pub content: Content,
    indexes: BTreeMap<String, IpIndex>,
    times: BTreeMap<String, TimeIndex>,
}

impl Reference {
    /// Parses `bytes` and builds the indexes of `specs` (JSON only).
    pub fn parse(bytes: Vec<u8>, format: Format, specs: &Specs) -> Result<Self, String> {
        let generation = decyra_sdk::sha256_hex(&bytes);
        let content = match format {
            Format::Mmdb => {
                Content::Mmdb(Reader::from_source(bytes).map_err(|e| format!("mmdb: {e}"))?)
            }
            Format::Json => {
                Content::Json(serde_json::from_slice(&bytes).map_err(|e| format!("json: {e}"))?)
            }
            Format::Csv => Content::Json(crate::csv::document(&bytes, &specs.csv)?),
        };
        let (indexes, times) = match &content {
            Content::Json(document) => (
                built(&specs.indexes, |spec| IpIndex::build(spec, document))?,
                built(&specs.times, |spec| TimeIndex::build(spec, document))?,
            ),
            Content::Mmdb(_) => (BTreeMap::new(), BTreeMap::new()),
        };
        Ok(Self {
            generation,
            content,
            indexes,
            times,
        })
    }

    /// Counts and logs the rows each index left out (`onInvalid: skip`).
    pub fn report_skipped(&self, datasource: &str) {
        let address = self.indexes.iter().map(|(n, i)| (n, i.skipped()));
        let time = self.times.iter().map(|(n, i)| (n, i.skipped()));
        for (name, skipped) in address.chain(time) {
            if skipped.rows == 0 {
                continue;
            }
            let rows = u64::try_from(skipped.rows).unwrap_or(u64::MAX);
            decyra_sdk::ops::count_skipped(datasource, name, rows);
            warn!(
                datasource, index = %name, generation = %self.generation, rows = skipped.rows,
                first = ?skipped.first, "invalid rows left out of the index"
            );
        }
    }

    /// An address index of this generation.
    pub fn index(&self, name: &str) -> Option<&IpIndex> {
        self.indexes.get(name)
    }

    /// A time index of this generation.
    pub fn time(&self, name: &str) -> Option<&TimeIndex> {
        self.times.get(name)
    }

    /// The generation and, for a database, its metadata; for a document
    /// with indexes their sizes.
    pub fn info(&self) -> Value {
        let Content::Mmdb(reader) = &self.content else {
            let mut info = json!({"loaded": true, "generation": self.generation, "format": "json"});
            if !self.indexes.is_empty() {
                let sizes = self.indexes.iter().map(|(n, i)| (n.clone(), i.info()));
                info["indexes"] = Value::Object(sizes.collect());
            }
            if !self.times.is_empty() {
                let sizes = self.times.iter().map(|(n, i)| (n.clone(), i.info()));
                info["timeIndexes"] = Value::Object(sizes.collect());
            }
            return info;
        };
        let meta = reader.metadata();
        json!({
            "loaded": true, "generation": self.generation, "format": "mmdb",
            "buildEpoch": meta.build_epoch, "nodeCount": meta.node_count,
            "databaseType": meta.database_type, "ipVersion": meta.ip_version,
            "recordSize": meta.record_size, "languages": meta.languages,
            "description": meta.description,
        })
    }
}

/// Delivers the current generation of one reference datasource.
#[async_trait]
pub trait ReferenceSource: Send + Sync {
    /// Fails while there is no good generation.
    fn current(&self) -> Result<Arc<Reference>, String>;

    /// Looks for a newer generation now; data fixed for the revision has none.
    async fn refresh(&self) -> Result<(), String> {
        Ok(())
    }

    /// The names of the address indexes each generation has.
    fn indexes(&self) -> Vec<String> {
        Vec::new()
    }

    /// The names of the time indexes each generation has.
    fn time_indexes(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Every index of `specs`, built by `build`; the first failure names it.
fn built<S, I>(
    specs: &BTreeMap<String, S>,
    build: impl Fn(&S) -> Result<I, String>,
) -> Result<BTreeMap<String, I>, String> {
    (specs.iter())
        .map(|(name, spec)| {
            Ok((
                name.clone(),
                build(spec).map_err(|e| format!("index '{name}': {e}"))?,
            ))
        })
        .collect()
}

/// The content name of a reference datasource's generations.
pub(crate) const CONTENT: &str = "data";

/// Data behind a pointer, refreshed in the background.
pub(crate) struct Pointed {
    /// The datasource's name (labels, log).
    pub datasource: String,
    /// What is served and how checks went.
    pub generations: Arc<decyra_sdk::Generations>,
    pub fetcher: Fetcher,
    pub pointer: Location,
    pub format: Format,
    /// The pointer's artifact to load instead of its main document.
    pub artifact: Option<String>,
    /// A missing pointer is no error: there is no generation yet.
    pub optional: bool,
    /// Built for every generation.
    pub specs: Arc<Specs>,
    pub current: ArcSwapOption<Reference>,
    /// One check at a time; holds the pointer's `ETag` once its data is current.
    pub etag: Mutex<Option<String>>,
}

#[async_trait]
impl ReferenceSource for Pointed {
    fn current(&self) -> Result<Arc<Reference>, String> {
        self.current
            .load_full()
            .ok_or_else(|| "no reference data loaded yet".to_owned())
    }

    /// Follows the pointer; loads and switches when it names new data.
    async fn refresh(&self) -> Result<(), String> {
        let checked = self.check().await;
        match (&checked, self.current.load().as_ref()) {
            (Err(_), _) => self.generations.failed(CONTENT),
            (Ok(()), Some(current)) => self.generations.verified(CONTENT, &current.generation),
            (Ok(()), None) => {}
        }
        checked
    }

    fn indexes(&self) -> Vec<String> {
        self.specs.indexes.keys().cloned().collect()
    }

    fn time_indexes(&self) -> Vec<String> {
        self.specs.times.keys().cloned().collect()
    }
}

impl Pointed {
    /// One check of the pointer; an optional missing one is no error.
    async fn check(&self) -> Result<(), String> {
        let mut etag = self.etag.lock().await;
        let (bytes, tag) = match self.fetcher.fetch(&self.pointer, etag.as_deref()).await? {
            Fetched::Found(bytes, tag) => (bytes, tag),
            Fetched::NotModified => return Ok(()),
            Fetched::Missing if self.optional => return Ok(()),
            Fetched::Missing => return Err(format!("pointer {}: not found", self.pointer)),
        };
        let entry = PointerDoc::parse(&bytes)?.entry(self.artifact.as_deref())?;
        let unchanged = self
            .current
            .load()
            .as_ref()
            .is_some_and(|r| r.generation.eq_ignore_ascii_case(&entry.sha256));
        if !unchanged {
            self.load(&entry).await?;
        }
        *etag = tag;
        Ok(())
    }

    async fn load(&self, entry: &Entry) -> Result<(), String> {
        let location = self.pointer.join(&entry.location)?;
        let bytes = self.fetcher.bytes(&location).await?;
        let bytes = verified(bytes, Some(&entry.sha256)).map_err(|e| format!("{location}: {e}"))?;
        // Parsing and indexing large lists is work for a blocking thread.
        let (format, specs) = (self.format, Arc::clone(&self.specs));
        let parsed = tokio::task::spawn_blocking(move || Reference::parse(bytes, format, &specs));
        let reference = parsed.await.map_err(|e| e.to_string())??;
        reference.report_skipped(&self.datasource);
        info!(generation = %reference.generation, "reference data loaded");
        self.current.store(Some(Arc::new(reference)));
        Ok(())
    }
}

/// Refreshes until the revision that holds the source is gone.
pub(crate) async fn keep_current(source: Weak<Pointed>, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        let Some(source) = source.upgrade() else {
            return;
        };
        if let Err(error) = source.refresh().await {
            warn!(%error, "reference data not refreshed, the last good one stays");
        }
    }
}

/// Data fixed for the revision (a bundle file).
pub(crate) struct Fixed(pub Arc<Reference>);

impl ReferenceSource for Fixed {
    fn current(&self) -> Result<Arc<Reference>, String> {
        Ok(Arc::clone(&self.0))
    }

    fn indexes(&self) -> Vec<String> {
        self.0.indexes.keys().cloned().collect()
    }

    fn time_indexes(&self) -> Vec<String> {
        self.0.times.keys().cloned().collect()
    }
}
