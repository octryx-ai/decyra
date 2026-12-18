//! Nodes for jobs that check reference data before they publish it:
//! `reference_info` (generation and database metadata) and
//! `geoip_compare` (how many addresses two databases answer differently).

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use maxminddb::Reader;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::data::{Content, Reference, ReferenceSource};
use crate::nodes::{at, lookup, source};

pub(crate) struct InfoType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct InfoConfig {
    /// The `reference` store described.
    source: String,
    /// Checks the pointer for a newer generation first.
    #[serde(default)]
    fresh: bool,
}

struct Info {
    source: Arc<dyn ReferenceSource>,
    fresh: bool,
}

impl NodeType for InfoType {
    fn kind(&self) -> &'static str {
        "reference_info"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<InfoConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let fields = [
            ("loaded", "boolean"),
            ("generation", "text"),
            ("format", "text"),
            ("buildEpoch", "number"),
            ("nodeCount", "number"),
            ("databaseType", "text"),
            ("ipVersion", "number"),
        ];
        fields.map(|(name, kind)| Variable::new(name, kind)).into()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: InfoConfig = parse_config(config)?;
        Ok(Box::new(Info {
            source: source(cx, &config.source)?,
            fresh: config.fresh,
        }))
    }
}

#[async_trait]
impl Node for Info {
    async fn run(&self, _ev: &mut Eval<'_>) -> Result<Value, String> {
        if self.fresh {
            self.source.refresh().await?;
        }
        Ok(self
            .source
            .current()
            .map_or_else(|_| json!({"loaded": false}), |r| r.info()))
    }
}

pub(crate) struct CompareType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CompareConfig {
    /// Two `reference` datasources of format mmdb, e.g. the live one and a
    /// candidate behind a second pointer.
    old: String,
    /// The other `reference` store of format `mmdb`, e.g. a candidate behind a second pointer.
    new: String,
    /// The addresses to look up (a template giving a list).
    ips: Value,
    /// Output name → dot path in the record, e.g. `{country:
    /// country.iso_code, asn: autonomous_system_number}`.
    fields: BTreeMap<String, String>,
    /// Checks both pointers for a newer generation first.
    #[serde(default)]
    fresh: bool,
}

struct Compare {
    old: Arc<dyn ReferenceSource>,
    new: Arc<dyn ReferenceSource>,
    ips: Template,
    fields: Arc<BTreeMap<String, String>>,
    fresh: bool,
}

impl NodeType for CompareType {
    fn kind(&self) -> &'static str {
        "geoip_compare"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<CompareConfig>()
    }

    fn outputs(&self, _config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let fields = [
            ("checked", "number"),
            ("invalid", "number"),
            ("changed", "any"),
            ("share", "any"),
            ("old", "any"),
            ("new", "any"),
        ];
        fields.map(|(name, kind)| Variable::new(name, kind)).into()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: CompareConfig = parse_config(config)?;
        if config.fields.is_empty() {
            return Err("fields: name at least one field to compare".into());
        }
        Ok(Box::new(Compare {
            old: source(cx, &config.old)?,
            new: source(cx, &config.new)?,
            ips: cx.template(&config.ips)?,
            fields: Arc::new(config.fields),
            fresh: config.fresh,
        }))
    }
}

#[async_trait]
impl Node for Compare {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        if self.fresh {
            self.old.refresh().await?;
            self.new.refresh().await?;
        }
        let (old, new) = (self.old.current()?, self.new.current()?);
        let Value::Array(ips) = ev.template(&self.ips)? else {
            return Err("ips must be a list".into());
        };
        let fields = Arc::clone(&self.fields);
        // Many lookups and record decodes: off the async workers.
        let count = move || compare(&old, &new, &ips, &fields);
        tokio::task::spawn_blocking(count)
            .await
            .map_err(|e| e.to_string())?
    }
}

fn database(reference: &Reference) -> Result<&Reader<Vec<u8>>, String> {
    match &reference.content {
        Content::Mmdb(reader) => Ok(reader),
        Content::Json(_) => Err("geoip_compare needs references of format mmdb".into()),
    }
}

/// Counts per field the addresses whose value differs; an address found in
/// only one database differs in every field that is set there.
#[allow(clippy::cast_precision_loss)]
fn compare(
    old: &Reference,
    new: &Reference,
    ips: &[Value],
    fields: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let (old_db, new_db) = (database(old)?, database(new)?);
    let mut changed: BTreeMap<&str, u64> = fields.keys().map(|k| (k.as_str(), 0)).collect();
    let (mut checked, mut invalid) = (0_u64, 0_u64);
    for ip in ips {
        let Some(ip) = ip.as_str().and_then(|t| t.trim().parse::<IpAddr>().ok()) else {
            invalid += 1;
            continue;
        };
        checked += 1;
        let before = lookup(old_db, ip)?.1.unwrap_or_default();
        let after = lookup(new_db, ip)?.1.unwrap_or_default();
        for (name, path) in fields {
            if at(&before, path) != at(&after, path) {
                *changed.entry(name.as_str()).or_default() += 1;
            }
        }
    }
    let share: BTreeMap<&str, f64> = changed
        .iter()
        .map(|(name, n)| {
            (
                *name,
                if checked == 0 {
                    0.0
                } else {
                    *n as f64 / checked as f64
                },
            )
        })
        .collect();
    Ok(json!({
        "checked": checked, "invalid": invalid, "changed": changed, "share": share,
        "old": old.info(), "new": new.info(),
    }))
}
