//! Module `reference`: datasource `reference` holds reference data — a
//! `MaxMind` database (`GeoIP`, ASN), a JSON document (e.g. exchange rates) or
//! CSV rows such as currency lists (`csv.rs`, read as a JSON document) —
//! from a bundle file or behind a pointer (HTTP(S) or S3) that a job updates.
//! Behind a pointer the data is reloaded without a new revision; a new
//! generation is used only when its SHA-256 matches the pointer. A pointer
//! may name artifacts next to its main document (`pointer.rs`); `artifact`
//! loads one of them. With `optional` the revision loads before there is a
//! pointer; readers fail (or give their default) until a generation loads.
//! A JSON document may have address `indexes` and `timeIndexes` (values
//! valid from a point in time, e.g. exchange rates) over its lists, built
//! once per generation (`index.rs`, `time.rs`).
//! Nodes: `geoip` (an address in an MMDB), `reference_value` (a value of a
//! JSON document), `ip_lookup` (an address in the indexes), `reference_at`
//! (a key at a point in time in a time index),
//! `reference_publish` (for jobs), `reference_info` (generation, database
//! metadata, index sizes) and `geoip_compare` (two databases).

mod at;
mod compare;
mod csv;
mod data;
mod fetch;
mod index;
mod lookup;
mod moment;
mod nodes;
mod order;
mod pointer;
mod publish;
mod rows;
mod time;

use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use decyra_sdk::{
    Config, ConnectCx, Connection, DatasourceType, Registry, async_trait, parse_config,
};
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

pub use csv::CsvSpec;
pub use data::{Content, Format, Indexes, Reference, ReferenceSource, Specs};
pub use index::{Column, Duplicates, IndexSpec, IpIndex, Mapped, Match, OnInvalid, Pick, Skipped};
pub use moment::Unit;
pub use time::{TimeIndex, TimeIndexSpec, TimeIndexes};

use crate::data::{Fixed, Pointed, keep_current};
use crate::fetch::{Fetcher, Location, verified};

decyra_sdk::register!("reference", register);

fn register(registry: &mut Registry) {
    registry.datasource(ReferenceType);
    registry.node(nodes::GeoIpType);
    registry.node(nodes::ValueType);
    registry.node(lookup::LookupType);
    registry.node(at::AtType);
    registry.node(publish::PublishType);
    registry.node(compare::InfoType);
    registry.node(compare::CompareType);
}

struct ReferenceType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReferenceConfig {
    /// What the data is: `mmdb` (a `MaxMind` database such as `GeoIP` or ASN), `json` (a document, e.g.
    /// exchange rates) or `csv` (rows, or a zip with one CSV file).
    format: Format,
    /// A bundle file (fixed for the revision); or `pointer`.
    file: Option<String>,
    /// With `file`: the SHA-256 the file must have.
    sha256: Option<String>,
    /// A JSON pointer `{"location", "sha256"}` at an HTTP(S) URL or
    /// `s3://bucket/key`, followed every `refreshSeconds`.
    pointer: Option<String>,
    /// With `pointer`: the artifact of that name instead of the main document.
    artifact: Option<String>,
    /// With `pointer`: the revision loads even when the pointer is missing
    /// or unreachable; the refresh keeps trying.
    #[serde(default)]
    optional: bool,
    /// With `pointer`: how often the pointer is read again for a new generation (default 300).
    #[serde(default = "default_refresh")]
    refresh_seconds: u64,
    /// With `pointer`: the time a download may take (default 30000).
    #[serde(default = "default_timeout")]
    timeout_millis: u64,
    /// S3: region and (for local emulators) endpoint.
    region: Option<String>,
    /// S3: another endpoint, e.g. a local emulator.
    endpoint: Option<String>,
    /// JSON: address indexes over lists of the document, by name, built
    /// for every generation, e.g. `{relay: {match: network, path:
    /// lists.relay, column: 0, value: 1}}`.
    #[serde(default)]
    indexes: Indexes,
    /// JSON: time indexes over lists of the document, by name, built for
    /// every generation, e.g. `{rates: {path: rates, key: currency, value:
    /// rate}}` over rows `{currency, from, rate}`.
    #[serde(default)]
    time_indexes: TimeIndexes,
    /// CSV: the delimiter and, for one object key → value, the `key` and
    /// `value` columns (`{delimiter: ";", key: CurrencyCode, value:
    /// ExchangeRate}`).
    csv: Option<CsvSpec>,
}

impl ReferenceConfig {
    fn check(&self) -> Result<(), String> {
        let any = !self.indexes.is_empty() || !self.time_indexes.is_empty();
        if any && !matches!(self.format, Format::Json | Format::Csv) {
            return Err("indexes need format json or csv".into());
        }
        if self.csv.is_some() && self.format != Format::Csv {
            return Err("`csv` needs format csv".into());
        }
        self.csv.as_ref().map_or(Ok(()), CsvSpec::check)?;
        for (name, spec) in &self.indexes {
            if name == "ip" || name.is_empty() {
                return Err(format!("index name '{name}' is reserved or empty"));
            }
            spec.check().map_err(|e| format!("index '{name}': {e}"))?;
        }
        if let Some(name) =
            (self.time_indexes.keys()).find(|n| n.is_empty() || self.indexes.contains_key(*n))
        {
            return Err(format!(
                "time index name '{name}' is empty or an address index"
            ));
        }
        Ok(())
    }

    fn specs(&self) -> Specs {
        Specs {
            indexes: self.indexes.clone(),
            times: self.time_indexes.clone(),
            csv: self.csv.clone().unwrap_or_default(),
        }
    }
}

fn default_refresh() -> u64 {
    300
}

fn default_timeout() -> u64 {
    30_000
}

#[async_trait]
impl DatasourceType for ReferenceType {
    fn kind(&self) -> &'static str {
        "reference"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ReferenceConfig>()
    }

    async fn connect(&self, config: &Config, cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: ReferenceConfig = parse_config(config)?;
        config.check()?;
        let generations = Arc::new(decyra_sdk::Generations::default());
        let native: Vec<Arc<dyn Any + Send + Sync>> = match (&config.file, &config.pointer) {
            (Some(_), None) if config.optional || config.artifact.is_some() => {
                return Err("optional and artifact need a pointer".into());
            }
            (Some(file), None) => {
                let bytes = cx.file_bytes(file)?.to_vec();
                let bytes = verified(bytes, config.sha256.as_deref())
                    .map_err(|e| format!("{file}: {e}"))?;
                let reference = Reference::parse(bytes, config.format, &config.specs())?;
                reference.report_skipped(cx.datasource());
                generations.verified(data::CONTENT, &reference.generation);
                let fixed = Fixed(Arc::new(reference));
                vec![Arc::new(Arc::new(fixed) as Arc<dyn ReferenceSource>)]
            }
            (None, Some(pointer)) => {
                let behind = pointed(&config, pointer, cx.datasource(), &generations).await?;
                // Readers use the source; `reference_publish` writes through it.
                let source = Arc::clone(&behind) as Arc<dyn ReferenceSource>;
                vec![Arc::new(source), behind]
            }
            _ => return Err("give either file or pointer".into()),
        };
        Ok(Connection {
            native,
            generations: Some(generations),
            ..Connection::default()
        })
    }
}

/// Loads the current data once (the revision needs it), then keeps it fresh.
async fn pointed(
    config: &ReferenceConfig,
    pointer: &str,
    datasource: &str,
    generations: &Arc<decyra_sdk::Generations>,
) -> Result<Arc<Pointed>, String> {
    let pointer = Location::parse(pointer)?;
    let s3 = matches!(pointer, Location::S3 { .. })
        .then(|| (config.region.as_deref(), config.endpoint.as_deref()));
    let timeout = Duration::from_millis(config.timeout_millis);
    let fetcher = Fetcher::new(timeout, s3, datasource).await?;
    let source = Arc::new(Pointed {
        datasource: datasource.to_owned(),
        generations: Arc::clone(generations),
        fetcher,
        pointer,
        format: config.format,
        artifact: config.artifact.clone(),
        optional: config.optional,
        specs: Arc::new(config.specs()),
        current: ArcSwapOption::empty(),
        etag: tokio::sync::Mutex::new(None),
    });
    match source.refresh().await {
        Ok(()) => {}
        Err(error) if config.optional => {
            warn!(%error, "optional reference data not loaded yet, the refresh keeps trying");
        }
        Err(error) => return Err(error),
    }
    let every = Duration::from_secs(config.refresh_seconds.max(1));
    tokio::spawn(keep_current(Arc::downgrade(&source), every));
    Ok(source)
}
