//! Base64, base64url and base32 of the UTF-8 bytes of a text, and bytes
//! recoded between hex, base64, base64url and base32 (e.g. a digest).

use data_encoding::{BASE32, BASE64, BASE64URL_NOPAD, Encoding, HEXLOWER_PERMISSIVE};
use rhai::Engine;

use crate::{Result, error};

pub(crate) fn register(engine: &mut Engine) {
    for (kind, encoding) in [
        ("base64", BASE64),
        ("base64url", BASE64URL_NOPAD),
        ("base32", BASE32),
    ] {
        let encoder = encoding.clone();
        engine.register_fn(format!("{kind}_encode"), move |text: &str| {
            encoder.encode(text.as_bytes())
        });
        engine.register_fn(format!("{kind}_decode"), move |text: &str| {
            decode(kind, &encoding, text)
        });
    }
    engine.register_fn("recode", recode);
}

fn named(name: &str) -> Option<Encoding> {
    Some(match name {
        "hex" => HEXLOWER_PERMISSIVE,
        "base64" => BASE64,
        "base64url" => BASE64URL_NOPAD,
        "base32" => BASE32,
        _ => return None,
    })
}

/// The bytes `text` stands for in `from`, written in `to`.
fn recode(text: &str, from: &str, to: &str) -> Result<String> {
    let unknown = |e: &str| {
        error(
            "recode",
            format!("unknown encoding '{e}' (hex, base64, base64url, base32)"),
        )
    };
    let (source, target) = (
        named(from).ok_or_else(|| unknown(from))?,
        named(to).ok_or_else(|| unknown(to))?,
    );
    let bytes = source
        .decode(text.as_bytes())
        .map_err(|e| error("recode", format!("not valid {from} ({e})")))?;
    let out = target.encode(&bytes);
    Ok(if to == "hex" { out.to_lowercase() } else { out })
}

fn decode(kind: &str, encoding: &Encoding, text: &str) -> Result<String> {
    let name = format!("{kind}_decode");
    let bytes = encoding
        .decode(text.as_bytes())
        .map_err(|e| error(&name, format!("not valid {kind} ({e})")))?;
    String::from_utf8(bytes).map_err(|_| error(&name, "not valid UTF-8").into())
}
