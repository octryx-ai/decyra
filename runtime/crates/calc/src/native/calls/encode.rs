use super::{Mode, ResultValue, V, string};
use data_encoding::{BASE32, BASE64, BASE64URL_NOPAD, Encoding, HEXLOWER, HEXLOWER_PERMISSIVE};
use md5::{Digest, Md5};
use sha2::Sha256;
use uuid::Uuid;

pub(super) fn run(name: &str, args: &[V], _: Mode, _: usize) -> ResultValue {
    if name == "UUID5" {
        return uuid(string(&args[0])?, &args[1]);
    }
    if name == "RECODE" {
        let from = encoding(string(&args[1])?)?;
        let to = encoding(string(&args[2])?)?;
        if matches!(args[0], V::Blank) {
            return Ok(V::Blank);
        }
        let text = string(&args[0])?;
        if text.is_empty() {
            return Ok(V::Blank);
        }
        return Ok(from
            .decode(text.as_bytes())
            .map_or(V::Blank, |bytes| V::Text(to.encode(&bytes).into())));
    }
    if matches!(args[0], V::Blank) {
        return Ok(V::Blank);
    }
    let text = string(&args[0])?;
    if name == "HASH" {
        return hash(text, args);
    }
    let url = text
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_");
    Ok(BASE64URL_NOPAD
        .decode(url.as_bytes())
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map_or(V::Blank, |s| V::Text(s.into())))
}

fn encoding(name: &str) -> Result<Encoding, String> {
    Ok(match name {
        "hex" => HEXLOWER_PERMISSIVE,
        "base64" => BASE64,
        "base64url" => BASE64URL_NOPAD,
        "base32" => BASE32,
        _ => return Err("unknown byte encoding".into()),
    })
}

fn hash(text: &str, args: &[V]) -> ResultValue {
    let bytes = match args.get(3).map_or(Ok("utf8"), string)? {
        "utf8" => text.as_bytes().to_vec(),
        "utf16be" => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        _ => return Err("unknown character encoding".into()),
    };
    let digest = match string(&args[1])? {
        "md5" => Md5::digest(&bytes).to_vec(),
        "sha256" => Sha256::digest(&bytes).to_vec(),
        _ => return Err("unknown digest".into()),
    };
    let out = match string(&args[2])? {
        "hex" => HEXLOWER.encode(&digest),
        "base64" => BASE64.encode(&digest),
        _ => return Err("unknown output encoding".into()),
    };
    Ok(V::Text(out.into()))
}

fn uuid(namespace: &str, value: &V) -> ResultValue {
    let ns = match namespace {
        "url" => Uuid::NAMESPACE_URL,
        "dns" => Uuid::NAMESPACE_DNS,
        "oid" => Uuid::NAMESPACE_OID,
        "x500" => Uuid::NAMESPACE_X500,
        other => Uuid::parse_str(other).map_err(|e| e.to_string())?,
    };
    if matches!(value, V::Blank) {
        return Ok(V::Blank);
    }
    Ok(V::Text(
        Uuid::new_v5(&ns, string(value)?.as_bytes())
            .to_string()
            .into(),
    ))
}
