//! Module `text`: text functions for scripts and expressions that Rhai does
//! not have. `sha256(text)`: the SHA-256 of the UTF-8 bytes as lowercase hex.
//! `crc32(text)`: the CRC-32 (IEEE, as zlib) of the UTF-8 bytes as a number.
//! `from_json(text)`: any JSON value (Rhai's `parse_json` reads only objects),
//! converted like event payloads; invalid JSON is a script error.

use decyra_sdk::{Registry, ScriptPackage};
use sha2::{Digest, Sha256};

decyra_sdk::register!("text", register);

fn register(registry: &mut Registry) {
    registry.script_package(Text);
}

struct Text;

impl ScriptPackage for Text {
    fn register(&self, engine: &mut rhai::Engine) {
        engine.register_fn("sha256", |text: &str| sha256(text));
        engine.register_fn("from_json", from_json);
        engine.register_fn("crc32", |text: &str| {
            rhai::INT::from(crc32fast::hash(text.as_bytes()))
        });
    }
}

fn from_json(text: &str) -> Result<rhai::Dynamic, Box<rhai::EvalAltResult>> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    Ok(decyra_sdk::scripts::dynamic(&value)?)
}

fn sha256(text: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
}
