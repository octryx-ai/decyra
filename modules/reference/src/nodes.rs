//! Nodes on reference data: `geoip` looks an address up in a `MaxMind`
//! database, `reference_value` reads a value of a JSON document.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use maxminddb::Reader;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::data::{Content, ReferenceSource};

pub(crate) fn source(cx: &CompileCx<'_>, name: &str) -> Result<Arc<dyn ReferenceSource>, String> {
    let source = cx
        .connection(name)?
        .native::<Arc<dyn ReferenceSource>>()
        .ok_or_else(|| format!("datasource '{name}' holds no reference data"))?;
    Ok(Arc::clone(&source))
}

/// A dot path into a JSON value; missing parts give `null`.
pub(crate) fn at<'a>(value: &'a Value, path: &str) -> &'a Value {
    path.split('.')
        .filter(|p| !p.is_empty())
        .try_fold(value, |v, key| v.get(key))
        .unwrap_or(&Value::Null)
}

pub(crate) struct GeoIpType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GeoIpConfig {
    /// The `reference` store of format `mmdb` (a `GeoIP` or ASN database).
    source: String,
    /// The address (a template).
    ip: Value,
    /// Output name → dot path in the record, e.g. `{country: country.iso_code,
    /// asn: autonomous_system_number}`; without it the whole record.
    #[serde(default)]
    fields: BTreeMap<String, String>,
}

struct GeoIp {
    source: Arc<dyn ReferenceSource>,
    ip: Template,
    fields: BTreeMap<String, String>,
}

impl NodeType for GeoIpType {
    fn kind(&self) -> &'static str {
        "geoip"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<GeoIpConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let fields =
            parse_config::<GeoIpConfig>(config).map_or_else(|_| BTreeMap::new(), |c| c.fields);
        let mut outputs = vec![
            Variable::new("found", "boolean"),
            Variable::new("network", "text"),
        ];
        outputs.extend(fields.keys().map(|name| Variable::new(name.clone(), "any")));
        outputs
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: GeoIpConfig = parse_config(config)?;
        Ok(Box::new(GeoIp {
            source: source(cx, &config.source)?,
            ip: cx.template(&config.ip)?,
            fields: config.fields,
        }))
    }
}

#[async_trait]
impl Node for GeoIp {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let reference = self.source.current()?;
        let Content::Mmdb(reader) = &reference.content else {
            return Err("geoip needs a reference of format mmdb".into());
        };
        let ip = match ev.template(&self.ip)? {
            Value::String(text) => text.trim().parse::<IpAddr>().ok(),
            _ => None,
        };
        let Some(ip) = ip else {
            return Ok(json!({"found": false}));
        };
        let (network, record) = lookup(reader, ip)?;
        let Some(record) = record else {
            return Ok(json!({"found": false, "network": network}));
        };
        let mut out = Map::from_iter([
            ("found".to_owned(), json!(true)),
            ("network".to_owned(), json!(network)),
        ]);
        if self.fields.is_empty() {
            out.insert("record".into(), record);
        } else {
            for (name, path) in &self.fields {
                out.insert(name.clone(), at(&record, path).clone());
            }
        }
        Ok(Value::Object(out))
    }
}

/// The network and the record (if any) of an address.
pub(crate) fn lookup(
    reader: &Reader<Vec<u8>>,
    ip: IpAddr,
) -> Result<(Option<String>, Option<Value>), String> {
    let result = reader.lookup(ip).map_err(|e| format!("geoip: {e}"))?;
    let network = result.network().map(|n| n.to_string()).ok();
    let record = result.decode().map_err(|e| format!("geoip: {e}"))?;
    Ok((network, record))
}

pub(crate) struct ValueType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ValueConfig {
    /// The `reference` store whose current document is read.
    source: String,
    /// Dot path into the document (a template), e.g. `rates.${event.currency}`.
    path: Value,
    /// Checks the pointer for a newer generation before reading (with
    /// `ETag` over HTTP(S)), e.g. for a job that runs right after another
    /// one published.
    #[serde(default)]
    fresh: bool,
    /// The value (a template) while no generation is loaded or when the
    /// path finds nothing.
    default: Option<Value>,
}

struct ReferenceValue {
    source: Arc<dyn ReferenceSource>,
    path: Template,
    fresh: bool,
    default: Option<Template>,
}

impl NodeType for ValueType {
    fn kind(&self) -> &'static str {
        "reference_value"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ValueConfig>()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: ValueConfig = parse_config(config)?;
        Ok(Box::new(ReferenceValue {
            source: source(cx, &config.source)?,
            path: cx.template(&config.path)?,
            fresh: config.fresh,
            default: config.default.map(|d| cx.template(&d)).transpose()?,
        }))
    }
}

#[async_trait]
impl Node for ReferenceValue {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        if self.fresh {
            self.source.refresh().await?;
        }
        let found = match (self.source.current(), &self.default) {
            (Ok(reference), _) => {
                let Content::Json(document) = &reference.content else {
                    return Err("reference_value needs a reference of format json".into());
                };
                let path = ev.template(&self.path)?;
                at(document, path.as_str().unwrap_or_default()).clone()
            }
            (Err(_), Some(_)) => Value::Null,
            (Err(error), None) => return Err(error),
        };
        match &self.default {
            Some(default) if found.is_null() => ev.template(default),
            _ => Ok(found),
        }
    }
}
