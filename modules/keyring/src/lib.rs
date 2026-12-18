//! Module `keyring`: secret keys (e.g. per tenant token keys) used without
//! ever reaching a script, an output, a trace or a simulation. Datasource
//! `keyring` holds named keys, given as `${secret:…}` (base64 of the key
//! bytes); node `keyed_hash` computes HMAC-SHA256 of texts with one of them,
//! chosen per event (e.g. `token-${meta.tenant}`).
//!
//! ```yaml
//! kind: Datasource
//! metadata: {name: keys}
//! spec: {type: keyring, keys: {token-alpha: "${secret:token-alpha}"}}
//! ---
//! - id: tokens
//!   type: keyed_hash
//!   source: keys
//!   key: "token-${meta.tenant}"
//!   encoding: base64url        # hex (default) | base64 | base64url | base32
//!   hashes:
//!     card: "${nodes.input.pan}"
//!     similar: {value: "${nodes.input.similar}", each: true}   # list → list of hashes
//! ```

use std::collections::BTreeMap;
use std::sync::Arc;

use data_encoding::{BASE32, BASE64, BASE64URL_NOPAD, Encoding, HEXLOWER};
use decyra_sdk::{
    CompileCx, Config, ConnectCx, Connection, DatasourceType, Eval, Node, NodeType, OutputsCx,
    Registry, Template, Variable, async_trait, parse_config,
};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::Sha256;

decyra_sdk::register!("keyring", register);

fn register(registry: &mut Registry) {
    registry.datasource(KeyringType);
    registry.node(KeyedHashType);
}

/// The keys by name; never serialized, never printed.
pub struct Keyring(BTreeMap<String, Vec<u8>>);

impl std::fmt::Debug for Keyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Keyring({} keys)", self.0.len())
    }
}

struct KeyringType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct KeyringConfig {
    /// Name → key bytes in base64; give them as `${secret:name}`.
    keys: BTreeMap<String, String>,
}

#[async_trait]
impl DatasourceType for KeyringType {
    fn kind(&self) -> &'static str {
        "keyring"
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<KeyringConfig>()
    }

    async fn connect(&self, config: &Config, _cx: &ConnectCx<'_>) -> Result<Connection, String> {
        let config: KeyringConfig = parse_config(config)?;
        let mut keys = BTreeMap::new();
        for (name, encoded) in config.keys {
            let key = BASE64
                .decode(encoded.trim().as_bytes())
                .map_err(|_| format!("key '{name}' is not base64"))?;
            if key.is_empty() {
                return Err(format!("key '{name}' is empty"));
            }
            keys.insert(name, key);
        }
        Ok(Connection {
            native: vec![Arc::new(Keyring(keys))],
            ..Connection::default()
        })
    }
}

struct KeyedHashType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct KeyedHashConfig {
    /// The store of type `keyring` that holds the keys.
    source: String,
    /// Which key (a template), e.g. `token-${meta.tenant}`.
    key: Value,
    /// Output name → the text to hash (a template); `null` stays `null`.
    /// `{value, each: true}` hashes each element of a list.
    hashes: BTreeMap<String, Hashed>,
    /// How the HMAC is written: `hex` (the default), `base64`, `base64url` or `base32`.
    #[serde(default)]
    encoding: Output,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum Hashed {
    /// `{value, each}`: with `each: true` the value is a list (or `null`)
    /// and each element is hashed, in order.
    Each(Each),
    /// The text to hash (a template); not text: its JSON.
    One(Value),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Each {
    value: Value,
    #[serde(default)]
    each: bool,
}

impl Hashed {
    fn parts(&self) -> (&Value, bool) {
        match self {
            Self::Each(each) => (&each.value, each.each),
            Self::One(value) => (value, false),
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Output {
    #[default]
    Hex,
    Base64,
    Base64url,
    Base32,
}

impl Output {
    fn encoding(self) -> Encoding {
        match self {
            Self::Hex => HEXLOWER,
            Self::Base64 => BASE64,
            Self::Base64url => BASE64URL_NOPAD,
            Self::Base32 => BASE32,
        }
    }
}

struct KeyedHash {
    keyring: Arc<Keyring>,
    key: Template,
    /// Output name, template, whether each element of a list is hashed.
    hashes: Vec<(String, Template, bool)>,
    encoding: Encoding,
}

impl NodeType for KeyedHashType {
    fn kind(&self) -> &'static str {
        "keyed_hash"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<KeyedHashConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let hashes =
            parse_config::<KeyedHashConfig>(config).map_or_else(|_| BTreeMap::new(), |c| c.hashes);
        (hashes.iter())
            .map(|(name, hashed)| {
                let kind = if hashed.parts().1 { "list" } else { "text" };
                Variable::new(name.clone(), kind)
            })
            .collect()
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: KeyedHashConfig = parse_config(config)?;
        let keyring = cx
            .connection(&config.source)?
            .native::<Keyring>()
            .ok_or_else(|| format!("datasource '{}' holds no keys", config.source))?;
        let mut hashes = Vec::new();
        for (name, hashed) in &config.hashes {
            let (value, each) = hashed.parts();
            hashes.push((name.clone(), cx.template(value)?, each));
        }
        Ok(Box::new(KeyedHash {
            keyring,
            key: cx.template(&config.key)?,
            hashes,
            encoding: config.encoding.encoding(),
        }))
    }
}

#[async_trait]
impl Node for KeyedHash {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let name = ev.template(&self.key)?;
        let name = name.as_str().ok_or("key must name a key")?;
        // The key's name only: which key, never its bytes.
        let key = self
            .keyring
            .0
            .get(name)
            .ok_or_else(|| format!("no key '{name}'"))?;
        let mut out = Map::new();
        for (output, template, each) in &self.hashes {
            let value = match (ev.template(template)?, each) {
                (Value::Array(list), true) => (list.iter())
                    .map(|item| self.hash(key, item))
                    .collect::<Result<_, _>>()?,
                (Value::Null, true) => Value::Null,
                // Never the value itself: it is what the hash protects.
                (_, true) => return Err(format!("hashes.{output}: each needs a list")),
                (one, false) => self.hash(key, &one)?,
            };
            out.insert(output.clone(), value);
        }
        Ok(Value::Object(out))
    }
}

impl KeyedHash {
    /// The hash of a text, or of another value's JSON; `null` stays `null`.
    fn hash(&self, key: &[u8], value: &Value) -> Result<Value, String> {
        Ok(match value {
            Value::Null => Value::Null,
            Value::String(text) => Value::String(self.mac(key, text.as_bytes())?),
            other => Value::String(self.mac(key, other.to_string().as_bytes())?),
        })
    }

    fn mac(&self, key: &[u8], text: &[u8]) -> Result<String, String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|e| e.to_string())?;
        mac.update(text);
        Ok(self.encoding.encode(&mac.finalize().into_bytes()))
    }
}
