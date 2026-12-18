//! `HASH`, `RECODE`, `FROM_BASE64`, `UUID5`: digests, byte encodings and
//! name-based ids of texts. A blank text gives blank; text that is no valid
//! encoding gives blank (a lookup on odd data never fails a run); a wrong
//! algorithm, encoding or namespace name is an error.

use data_encoding::{BASE32, BASE64, BASE64URL_NOPAD, Encoding, HEXLOWER, HEXLOWER_PERMISSIVE};
use md5::{Digest, Md5};
use rhai::{Dynamic, Engine, ImmutableString};
use sha2::Sha256;

use super::{Res, text_of};
use crate::runtime::fail;

fn text(s: String) -> Dynamic {
    Dynamic::from(ImmutableString::from(s))
}

/// `HASH(text, algorithm, encoding, [charset])`: the digest of the text's
/// bytes in `utf8` or `utf16be` (no byte-order mark), as `hex` (lower case)
/// or `base64` (padded).
fn hash(t: Dynamic, algorithm: Dynamic, encoding: Dynamic, charset: Dynamic) -> Res<Dynamic> {
    if t.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    let t = text_of(&t, "HASH")?;
    let bytes: Vec<u8> = match text_of(&charset, "HASH: charset")?.as_str() {
        "utf8" => t.as_bytes().to_vec(),
        "utf16be" => t.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        other => return fail(&format!("HASH: charset '{other}' is none of utf8, utf16be")),
    };
    let digest: Vec<u8> = match text_of(&algorithm, "HASH: algorithm")?.as_str() {
        "md5" => Md5::digest(&bytes).to_vec(),
        "sha256" => Sha256::digest(&bytes).to_vec(),
        other => return fail(&format!("HASH: algorithm '{other}' is none of md5, sha256")),
    };
    Ok(text(match text_of(&encoding, "HASH: encoding")?.as_str() {
        "hex" => HEXLOWER.encode(&digest),
        "base64" => BASE64.encode(&digest),
        other => return fail(&format!("HASH: encoding '{other}' is none of hex, base64")),
    }))
}

/// The byte encodings by name: hex (read in either case, written in lower
/// case), base64 (padded), base64url (unpadded), base32.
fn named(name: &str, what: &str) -> Res<Encoding> {
    Ok(match name {
        "hex" => HEXLOWER_PERMISSIVE,
        "base64" => BASE64,
        "base64url" => BASE64URL_NOPAD,
        "base32" => BASE32,
        other => {
            return fail(&format!(
                "{what}: encoding '{other}' is none of hex, base64, base64url, base32"
            ));
        }
    })
}

/// `RECODE(text, from, to)`: the bytes the text stands for in `from`,
/// written in `to`; not valid in `from` or empty → blank.
fn recode(t: Dynamic, from: Dynamic, to: Dynamic) -> Res<Dynamic> {
    let (from, to) = (text_of(&from, "RECODE: from")?, text_of(&to, "RECODE: to")?);
    let (source, target) = (named(&from, "RECODE")?, named(&to, "RECODE")?);
    if t.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    let t = text_of(&t, "RECODE")?;
    if t.is_empty() {
        return Ok(Dynamic::UNIT);
    }
    Ok(source.decode(t.as_bytes()).map_or(Dynamic::UNIT, |bytes| {
        let out = target.encode(&bytes);
        text(if to == "hex" { out.to_lowercase() } else { out })
    }))
}

/// `FROM_BASE64(text)`: base64 in either alphabet (`+/` or `-_`), padding
/// optional, as UTF-8 text; not valid or not UTF-8 → blank.
fn from_base64(t: Dynamic) -> Res<Dynamic> {
    if t.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    let t = text_of(&t, "FROM_BASE64")?;
    let url: String = (t.trim_end_matches('='))
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    let bytes = BASE64URL_NOPAD.decode(url.as_bytes()).ok();
    Ok(bytes
        .and_then(|b| String::from_utf8(b).ok())
        .map_or(Dynamic::UNIT, text))
}

/// `UUID5(namespace, name)`: the name-based UUID (version 5) of the name's
/// UTF-8 bytes; the namespace a UUID or `url`, `dns`, `oid`, `x500`.
fn uuid5(namespace: Dynamic, name: Dynamic) -> Res<Dynamic> {
    let ns = text_of(&namespace, "UUID5: namespace")?;
    let ns = match ns.as_str() {
        "url" => uuid::Uuid::NAMESPACE_URL,
        "dns" => uuid::Uuid::NAMESPACE_DNS,
        "oid" => uuid::Uuid::NAMESPACE_OID,
        "x500" => uuid::Uuid::NAMESPACE_X500,
        other => match uuid::Uuid::parse_str(other) {
            Ok(id) => id,
            Err(_) => {
                return fail(&format!(
                    "UUID5: namespace '{other}' is no UUID (or url, dns, oid, x500)"
                ));
            }
        },
    };
    if name.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    let name = text_of(&name, "UUID5")?;
    Ok(text(uuid::Uuid::new_v5(&ns, name.as_bytes()).to_string()))
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_hash", hash)
        .register_fn("formula_recode", recode)
        .register_fn("formula_from_base64", from_base64)
        .register_fn("formula_uuid5", uuid5);
}
