//! Compressed bundle files: `<name>.gz` (gzip) and `<name>.zst` (Zstandard)
//! are unpacked while the bundle loads and stand at `<name>` with their
//! content, so nodes read them like any other file. The suffix decides, the
//! magic bytes must agree. The digest (and a pointer's SHA-256) cover the
//! stored, compressed bytes; SHA-256 pins inside the bundle (a model's
//! `sha256`, package members) cover the content as nodes read it.

use std::io::Read;

/// Default bound of one unpacked file (zip-bomb protection).
pub const DEFAULT_MAX_INFLATED_BYTES: u64 = 1 << 30;

const GZIP: &[u8] = &[0x1f, 0x8b];
const ZSTD: &[u8] = &[0x28, 0xb5, 0x2f, 0xfd];

/// The path a file loads at and its content: unpacked for `.gz`/`.zst`, as
/// it is otherwise; at most `max` unpacked bytes.
pub(crate) fn inflate(path: &str, bytes: Vec<u8>, max: u64) -> Result<(String, Vec<u8>), String> {
    let (name, magic) = if let Some(name) = path.strip_suffix(".gz") {
        (name, GZIP)
    } else if let Some(name) = path.strip_suffix(".zst") {
        (name, ZSTD)
    } else {
        return Ok((path.to_owned(), bytes));
    };
    if name.is_empty() || name.ends_with('/') {
        return Ok((path.to_owned(), bytes));
    }
    if !bytes.starts_with(magic) {
        return Err("the suffix says compressed, the content is not".into());
    }
    let unpacked = if magic == GZIP {
        bounded(flate2::read::MultiGzDecoder::new(&bytes[..]), max)
    } else {
        let decoder = zstd::stream::read::Decoder::new(&bytes[..]).map_err(|e| e.to_string())?;
        bounded(decoder, max)
    }?;
    Ok((name.to_owned(), unpacked))
}

fn bounded(reader: impl Read, max: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    reader
        .take(max.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| format!("cannot unpack: {e}"))?;
    if out.len() as u64 > max {
        return Err(format!(
            "unpacks to more than {max} bytes (DECYRA_MAX_INFLATED_BYTES)"
        ));
    }
    Ok(out)
}
