//! `encryption` of a datasource: its state store stores every value
//! encrypted (`decyra_sdk::EncryptedStore`), outside a cache, so copies in
//! the cache are encrypted as well. Native handles that would write past
//! it see `Encrypted` and go through the store or refuse.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use decyra_model::Bundle;
use decyra_model::datasource::{EncryptionAlgorithm, EncryptionSpec};
use decyra_sdk::{Cipher, Connection, Connections, Encrypted, EncryptedStore, Encryption};

use crate::secrets::Secrets;

/// Every datasource of `bundle` with `encryption` behind its keys.
pub(crate) fn encrypt(
    bundle: &Bundle,
    secrets: &Secrets,
    connections: &mut Connections,
) -> Result<()> {
    for (name, datasource) in &bundle.datasources {
        let Some(spec) = &datasource.spec.encryption else {
            continue;
        };
        let connection = connections.get(name).cloned().unwrap_or_default();
        let resolve = |text: &str| secrets.secret_text(text);
        let encrypted = keys(spec, resolve)
            .and_then(|keys| encrypted(connection, keys))
            .map_err(|e| anyhow!("datasource '{name}': encryption: {e}"))?;
        connections.insert(name.clone(), encrypted);
    }
    Ok(())
}

/// The keys `spec` names, each given through `resolve` (`${secret:…}`) as
/// base64. Errors name the key, never its bytes.
///
/// # Errors
/// When a key does not resolve, is not base64 or does not fit its algorithm
/// (aes-256-gcm: 32 bytes), or new values would use aes-cbc-pkcs5 without
/// `legacyWrite`.
pub fn keys(
    spec: &EncryptionSpec,
    resolve: impl Fn(&str) -> Result<String, String>,
) -> Result<Encryption, String> {
    let cipher = |name: &str, text: &str, algorithm: EncryptionAlgorithm| {
        let encoded = resolve(text).map_err(|e| format!("key '{name}': {e}"))?;
        let bytes =
            (STANDARD.decode(encoded.trim())).map_err(|_| format!("key '{name}' is not base64"))?;
        Cipher::new(algorithm, &bytes).map_err(|e| format!("key '{name}': {e}"))
    };
    if spec.algorithm == EncryptionAlgorithm::AesCbcPkcs5 && !spec.legacy_write {
        return Err(format!(
            "key '{}': aes-cbc-pkcs5 is legacy, for reading values of another system \
             (oldKeys); new values use aes-256-gcm, or set legacyWrite: true",
            spec.key_id
        ));
    }
    let current = cipher(&spec.key_id, &spec.key, spec.algorithm)?;
    let mut old = BTreeMap::new();
    for (name, key) in &spec.old_keys {
        if *name == spec.key_id {
            return Err(format!("key '{name}' is keyId and in oldKeys"));
        }
        old.insert(name.clone(), cipher(name, &key.key, key.algorithm)?);
    }
    Ok(Encryption::new(
        (spec.key_id.clone(), current),
        old,
        spec.accept_plain,
    ))
}

/// `connection` with its state store encrypting with `keys`.
///
/// # Errors
/// When the connection offers no state store.
pub fn encrypted(mut connection: Connection, keys: Encryption) -> Result<Connection, String> {
    let inner = (connection.state.take()).ok_or("the datasource offers no state store")?;
    connection.state = Some(Arc::new(EncryptedStore {
        inner,
        encryption: Arc::new(keys),
    }));
    connection.native.push(Arc::new(Encrypted));
    Ok(connection)
}
