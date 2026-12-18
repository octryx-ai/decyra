//! Hashes and name-based ids.

use data_encoding::{BASE64, HEXLOWER};
use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest, Md5};
use rhai::Engine;
use sha2::Sha256;

use crate::{Result, error};

pub(crate) fn register(engine: &mut Engine) {
    engine
        .register_fn("hmac_sha256", |key: &str, msg: &str| {
            hmac_sha256("hmac_sha256", key, msg).map(|mac| HEXLOWER.encode(&mac))
        })
        .register_fn("hmac_sha256_b64", |key: &str, msg: &str| {
            hmac_sha256("hmac_sha256_b64", key, msg).map(|mac| BASE64.encode(&mac))
        })
        .register_fn("hmac_sha256_key64", |key: &str, msg: &str| {
            let key = BASE64
                .decode(key.as_bytes())
                .map_err(|e| error("hmac_sha256_key64", format!("key is not base64 ({e})")))?;
            hmac_bytes("hmac_sha256_key64", &key, msg).map(|mac| HEXLOWER.encode(&mac))
        })
        .register_fn("md5", |text: &str| {
            HEXLOWER.encode(&Md5::digest(text.as_bytes()))
        })
        .register_fn("md5_utf16be", md5_utf16be)
        .register_fn("uuid_v5", uuid_v5);
}

fn hmac_sha256(name: &str, key: &str, msg: &str) -> Result<Vec<u8>> {
    hmac_bytes(name, key.as_bytes(), msg)
}

fn hmac_bytes(name: &str, key: &[u8], msg: &str) -> Result<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|e| error(name, e))?;
    mac.update(msg.as_bytes());
    Ok(mac.finalize().into_bytes().to_vec())
}

fn md5_utf16be(text: &str) -> String {
    let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    HEXLOWER.encode(&Md5::digest(&bytes))
}

fn uuid_v5(namespace: &str, name: &str) -> Result<String> {
    let namespace = uuid::Uuid::parse_str(namespace)
        .map_err(|e| error("uuid_v5", format!("namespace is not a UUID ({e})")))?;
    Ok(uuid::Uuid::new_v5(&namespace, name.as_bytes()).to_string())
}
