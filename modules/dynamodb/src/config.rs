//! Datasource config of type `dynamodb`.

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DynamoConfig {
    /// Table name; `{field}` placeholders take values from the key object,
    /// e.g. `profiles-{tenant}` for one table per tenant.
    pub table: String,
    /// The table's key: `partition` (and optional `sort`) attribute, each with its `name` and
    /// `type` (`string`, the default, or `number`).
    pub key: KeySchema,
    /// The AWS region; by default the one of the AWS configuration.
    pub region: Option<String>,
    /// Overrides the AWS endpoint, e.g. for a local emulator.
    pub endpoint: Option<String>,
    /// Attribute holding the item version; enables `versionIs` and `modify`.
    pub version_field: Option<String>,
    /// Epoch-seconds attribute; expired items are reported as missing.
    pub expiry_field: Option<String>,
    /// Epoch-seconds attribute a write may set (`Stamp::updated_at`).
    pub updated_field: Option<String>,
    /// How a value maps onto an item: `{mode: native}` (top-level fields as
    /// attributes, the default) or `{mode: document, attribute, format}` (the
    /// whole value in one attribute).
    #[serde(default)]
    pub encoding: Encoding,
    /// Keeps the client's connections warm during low traffic; off by default.
    pub keep_warm: Option<KeepWarm>,
}

/// After `seconds` without a request, one `DescribeTable` on `table`.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeepWarm {
    /// At least 1, e.g. 15.
    pub seconds: u64,
    /// The table described; by default `table`, which then must not hold
    /// placeholders.
    pub table: Option<String>,
}

impl DynamoConfig {
    /// The keep-warm interval and table, when configured.
    pub fn keep_warm(&self) -> Result<Option<(std::time::Duration, String)>, String> {
        let Some(warm) = &self.keep_warm else {
            return Ok(None);
        };
        if warm.seconds == 0 {
            return Err("keepWarm.seconds must be at least 1".into());
        }
        let table = warm.table.clone().unwrap_or_else(|| self.table.clone());
        if table.contains('{') {
            return Err("keepWarm.table is needed when table has placeholders".into());
        }
        Ok(Some((std::time::Duration::from_secs(warm.seconds), table)))
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeySchema {
    pub partition: KeyAttribute,
    pub sort: Option<KeyAttribute>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyAttribute {
    pub name: String,
    #[serde(rename = "type", default)]
    pub ty: KeyType,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum KeyType {
    #[default]
    String,
    Number,
}

/// How a value maps onto an item.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum Encoding {
    /// Top-level fields become native attributes.
    #[default]
    Native,
    /// The whole value is stored in one attribute.
    Document {
        attribute: String,
        #[serde(default)]
        format: DocumentFormat,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DocumentFormat {
    /// JSON text (string attribute).
    #[default]
    Json,
    /// Format byte 0x01, then zstd (level 3) over JSON with sorted keys
    /// (binary attribute).
    Zstd,
}
