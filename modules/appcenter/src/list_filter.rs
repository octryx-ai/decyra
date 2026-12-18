//! A lists snapshot filtered to the lists the bundle assigns (`ListUse`):
//! asked for with `?lists=a,b`, it must hold every named list and nothing
//! else, and its generation digest binds the filter. The digest is computed
//! from the filter this side asked for, never from the document's
//! `listFilter`: frame prefix, name count, each name as text (unique,
//! sorted by UTF-8 bytes), entry count, the entry hashes sorted.

use std::fmt::Write as _;

use serde_json::Value;

use crate::frame::Frame;
use crate::manifest::at;

/// The query of a filtered snapshot: `?lists=` and the names, comma
/// separated, each percent-encoded beyond the unreserved characters.
pub(crate) fn query(names: &[String]) -> String {
    let encoded: Vec<String> = names.iter().map(|n| encode(n)).collect();
    format!("?lists={}", encoded.join(","))
}

fn encode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The generation digest of a snapshot filtered to `names` (unique and
/// sorted) over the entry `hashes`.
pub(crate) fn digest(prefix: &[u8], names: &[String], mut hashes: Vec<String>) -> String {
    hashes.sort_unstable();
    let mut frame = Frame::new(prefix);
    frame.count(names.len());
    for name in names {
        frame.text(name);
    }
    frame.count(hashes.len());
    hashes.iter().fold(&mut frame, |f, h| f.digest(h)).finish()
}

/// Every named list is in the manifest's `lists`, and every entry belongs
/// to a named list.
pub(crate) fn covered<'a>(
    names: &[String],
    manifest: &Value,
    mut entry_lists: impl Iterator<Item = &'a str>,
) -> Result<(), String> {
    let listed: Vec<&str> = (at(manifest, "lists").and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(|l| at(l, "list_name").and_then(Value::as_str))
        .collect();
    if names.iter().any(|n| !listed.contains(&n.as_str())) {
        return Err("missing_list".into());
    }
    if entry_lists.any(|list| !names.iter().any(|n| n == list)) {
        return Err("unrequested_list".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_joined_and_encoded() {
        let names = ["bin_blocklist".to_owned(), "mcc risk/ä".to_owned()];
        assert_eq!(
            super::query(&names),
            "?lists=bin_blocklist,mcc%20risk%2F%C3%A4"
        );
    }
}
