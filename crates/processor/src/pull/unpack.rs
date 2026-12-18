//! Unpacks a pulled release into the cache, checked against its digest.

use std::io::{Cursor, Read as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

/// Unpacks into `<cache>/<digest>`; the content must hash to `digest`
/// and unpack to at most `max_inflated` bytes in all. The manifest's
/// digest is over the unpacked folder, so it is unpacked into a staging
/// folder first and moved into place only once it matches.
pub(super) fn unpack(cache: &Path, zip: &[u8], digest: &str, max_inflated: u64) -> Result<PathBuf> {
    if !digest.chars().all(|c| c.is_ascii_hexdigit()) || digest.len() != 64 {
        bail!("invalid digest '{digest}'");
    }
    let target = cache.join(digest);
    if target.is_dir() && decyra_model::digest_dir(&target)? == digest {
        return Ok(target);
    }
    let staging = cache.join(format!("{digest}.partial"));
    let _ = std::fs::remove_dir_all(&staging);
    if let Err(error) = extract(zip, &staging, max_inflated) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error.context("unpack bundle"));
    }
    let actual = decyra_model::digest_dir(&staging)?;
    if actual != digest {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("digest mismatch: expected {digest}, got {actual}");
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&staging, &target)?;
    Ok(target)
}

/// Plain files and folders only, below `into`; stops as soon as the
/// unpacked bytes would pass `max` (the declared sizes may lie).
fn extract(zip: &[u8], into: &Path, max: u64) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip))?;
    let too_large = || anyhow!("unpacks to more than {max} bytes (DECYRA_MAX_INFLATED_BYTES)");
    let mut left = max;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let shown = String::from_utf8_lossy(entry.name_raw()).into_owned();
        let name = (entry.enclosed_name()).with_context(|| format!("unsafe path '{shown}'"))?;
        let path = into.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if entry.is_symlink() {
            bail!("link '{shown}' in the release");
        }
        if entry.size() > left {
            return Err(too_large());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(&path)?;
        let written = std::io::copy(&mut (&mut entry).take(left.saturating_add(1)), &mut out)?;
        left = left.checked_sub(written).ok_or_else(too_large)?;
    }
    Ok(())
}

/// `<cache>/<digest>` when it is there with that content (a release asked
/// for again, e.g. after the plugin folder changed): nothing to fetch.
pub(super) fn cached(cache: &Path, digest: &str) -> Option<PathBuf> {
    let target = cache.join(digest);
    let valid = digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit());
    let same = valid && target.is_dir() && decyra_model::digest_dir(&target).ok()? == digest;
    same.then_some(target)
}
