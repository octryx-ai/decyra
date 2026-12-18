//! The suite through value encryption, and what the store holds then: only
//! the encrypted form, plain values of before still readable, a wrong key a
//! clear error.

use std::collections::BTreeMap;
use std::sync::Arc;

use decyra_model::datasource::EncryptionAlgorithm;
use serde_json::{Value, json};

use super::{Keys, deadline, put, suite};
use crate::cipher::Cipher;
use crate::path::Path;
use crate::state::{EncryptedStore, Encryption, StateStore, Step, WriteOutcome};

/// `store` encrypting with key `key_id` of bytes `byte` (repeated).
///
/// # Panics
/// Never: a key of 32 bytes always fits aes-256-gcm.
#[must_use]
pub fn encrypted(store: Arc<dyn StateStore>, key_id: &str, byte: u8) -> Arc<dyn StateStore> {
    let cipher = Cipher::new(EncryptionAlgorithm::Aes256Gcm, &[byte; 32]).expect("key");
    let encryption = Encryption::new((key_id.to_owned(), cipher), BTreeMap::new(), true);
    Arc::new(EncryptedStore {
        inner: store,
        encryption: Arc::new(encryption),
    })
}

/// Every check of `suite` through encryption, then the stored form.
///
/// # Panics
/// When the store or the encryption breaks the contract.
pub async fn encrypted_suite(name: &str, store: Arc<dyn StateStore>) {
    let sealed = encrypted(Arc::clone(&store), "k1", 7);
    suite(&format!("{name} encrypted"), Arc::clone(&sealed)).await;
    let keys = Keys::new();
    let (raw, sealed) = (store.as_ref(), sealed.as_ref());
    let key = keys.key("secret");
    let value = json!({"card": "4111111111111111", "n": 1});
    put(sealed, &key, &value, None, None).await;
    let stored = read(raw, &key).await;
    let text = stored.to_string();
    assert!(
        stored.get(crate::state::ENCRYPTED_FIELD).is_some() && !text.contains("4111"),
        "{name}: stored encrypted, got {text}"
    );
    assert_eq!(read(sealed, &key).await, value, "{name}: read back");
    let wrong = encrypted(Arc::clone(&store), "k1", 8);
    let error = wrong.get(&key, deadline()).await.expect_err("wrong key");
    assert!(
        error.to_string().contains("key 'k1' does not decrypt"),
        "{name}: wrong key: {error}"
    );
    plain_of_before(name, raw, sealed, &keys).await;
}

/// A plain value of before reads as it is; an update encrypts it whole.
async fn plain_of_before(name: &str, raw: &dyn StateStore, sealed: &dyn StateStore, keys: &Keys) {
    let key = keys.key("plain");
    put(raw, &key, &json!({"a": 1, "b": 2}), None, None).await;
    assert_eq!(
        read(sealed, &key).await,
        json!({"a": 1, "b": 2}),
        "{name}: plain read"
    );
    let steps = [Step::Set(Path::parse("c").unwrap(), json!(3))];
    let written = sealed.update(&key, &steps, None, deadline()).await;
    assert_eq!(
        written.unwrap(),
        WriteOutcome::Applied,
        "{name}: update of plain"
    );
    let stored = read(raw, &key).await;
    assert_eq!(
        stored.as_object().map(serde_json::Map::len),
        Some(1),
        "{name}: plain fields gone: {stored}"
    );
    let all = json!({"a": 1, "b": 2, "c": 3});
    assert_eq!(read(sealed, &key).await, all, "{name}: updated plain");
}

async fn read(store: &dyn StateStore, key: &Value) -> Value {
    let read = store.get_consistent(key, deadline()).await;
    let read = read.unwrap_or_else(|e| panic!("get: {e}"));
    read.map_or_else(|| panic!("no value"), |r| r.value)
}
