//! LZ4 blocks of a text in the sized form: the uncompressed length as four
//! bytes, big endian, then the LZ4 block (the form of stored rule
//! simulation data), as BASE64.

use data_encoding::BASE64;
use rhai::Engine;

use crate::{Result, error};

pub(crate) fn register(engine: &mut Engine) {
    engine.register_fn("lz4_sized_encode", encode);
    engine.register_fn("lz4_sized_decode", decode);
}

fn encode(text: &str) -> Result<String> {
    let size = u32::try_from(text.len())
        .map_err(|_| error("lz4_sized_encode", "text longer than 4 GiB"))?;
    let mut out = size.to_be_bytes().to_vec();
    out.extend(lz4_flex::block::compress(text.as_bytes()));
    Ok(BASE64.encode(&out))
}

fn decode(data: &str) -> Result<String> {
    let name = "lz4_sized_decode";
    let bytes = BASE64
        .decode(data.as_bytes())
        .map_err(|e| error(name, format!("not BASE64 ({e})")))?;
    let (head, block) = bytes
        .split_at_checked(4)
        .ok_or_else(|| error(name, "shorter than its length"))?;
    let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let text = lz4_flex::block::decompress(block, size)
        .map_err(|e| error(name, format!("no LZ4 block ({e})")))?;
    Ok(String::from_utf8(text).map_err(|e| error(name, format!("not UTF-8 ({e})")))?)
}
