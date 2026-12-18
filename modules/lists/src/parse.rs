//! The rows of one list file, CSV (with a header) or JSON (an array of
//! objects), as entries of the list contract. Field names are the same in
//! both: `key`, `key_type`, `keys`, `tenant`, `risk_level`, `tags`,
//! `valid_from`, `valid_to`, `entry_id`, `source`, `reason` and, if given,
//! `list`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::contract::ListMeta;
use crate::index::ListEntry;

/// One row of a file: where it is (`file:line` or `file#index`) and what
/// it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub at: String,
    pub entry: ListEntry,
}

/// A row that could not be read: where, a short code and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub list: String,
    pub at: String,
    pub code: &'static str,
    pub message: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Tags {
    /// CSV: separated by `|`.
    Joined(String),
    List(Vec<String>),
}

/// Further key fields of an entry, by key type.
#[derive(Deserialize)]
#[serde(untagged)]
enum KeyFields {
    /// CSV: `type=key` separated by `|`.
    Joined(String),
    Map(BTreeMap<String, String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    list: Option<String>,
    key_type: Option<String>,
    /// May stay empty when `keys` names the key fields.
    #[serde(default)]
    key: String,
    keys: Option<KeyFields>,
    tenant: Option<String>,
    risk_level: Option<String>,
    tags: Option<Tags>,
    valid_from: Option<String>,
    valid_to: Option<String>,
    entry_id: Option<String>,
    source: Option<String>,
    reason: Option<String>,
}

/// Rows as read, each with its place, or why the whole file is unreadable.
type Raws = Result<Vec<(String, Result<Raw, String>)>, String>;

/// The rows of `file` of list `list`; rows that cannot be read are listed
/// apart and leave the others.
pub fn rows(list: &str, file: &str, content: &[u8], meta: &ListMeta) -> (Vec<Row>, Vec<Invalid>) {
    let invalid = |at: String, message: String| Invalid {
        list: list.to_owned(),
        at,
        code: "unreadable_row",
        message,
    };
    let json = std::path::Path::new(file)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let read = if json {
        from_json(file, content)
    } else {
        from_csv(file, content)
    };
    let raws = match read {
        Ok(raws) => raws,
        Err(message) => return (Vec::new(), vec![invalid(file.to_owned(), message)]),
    };
    let mut found = Vec::new();
    let mut problems = Vec::new();
    for (at, raw) in raws {
        match raw.and_then(|raw| entry(list, meta, raw)) {
            Ok(entry) => found.push(Row { at, entry }),
            Err(message) => problems.push(invalid(at, message)),
        }
    }
    (found, problems)
}

/// An array of objects; a row's place is `file#<position from 1>`.
fn from_json(file: &str, content: &[u8]) -> Raws {
    let values: Vec<serde_json::Value> =
        serde_json::from_slice(content).map_err(|e| e.to_string())?;
    Ok((values.into_iter().enumerate())
        .map(|(i, v)| {
            let raw = Raw::deserialize(v).map_err(|e| e.to_string());
            (format!("{file}#{}", i + 1), raw)
        })
        .collect())
}

/// A header, then one row per line; a row's place is `file:<line>`.
fn from_csv(file: &str, content: &[u8]) -> Raws {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::Headers)
        .from_reader(content);
    let headers = reader.headers().map_err(|e| e.to_string())?.clone();
    Ok((reader.records())
        .map(|record| match record {
            Ok(r) => {
                let at = format!("{file}:{}", r.position().map_or(0, csv::Position::line));
                let raw = r.deserialize::<Raw>(Some(&headers));
                (at, raw.map_err(|e| e.to_string()))
            }
            Err(e) => (file.to_owned(), Err(e.to_string())),
        })
        .collect())
}

fn entry(list: &str, meta: &ListMeta, raw: Raw) -> Result<ListEntry, String> {
    let text = |v: Option<String>| v.filter(|t| !t.trim().is_empty());
    if let Some(named) = text(raw.list).filter(|named| named != list) {
        return Err(format!(
            "row names list '{named}', the file is list '{list}'"
        ));
    }
    let (key_type, key, also) = key_fields(meta, text(raw.key_type), raw.key, raw.keys)?;
    let tenant = text(raw.tenant);
    let valid_from = text(raw.valid_from).or_else(|| meta.valid_from.clone());
    let valid_to = text(raw.valid_to).or_else(|| meta.valid_to.clone());
    let valid_from = valid_from.as_deref().map(epoch).transpose()?;
    let id = text(raw.entry_id).unwrap_or_else(|| {
        // An entry with several fields: all of them name it.
        let framed: String = std::iter::once(key.clone())
            .chain(also.iter().map(|(t, k)| format!("\0{t}\0{k}")))
            .collect();
        generated_id(list, &key_type, &framed, tenant.as_deref(), valid_from)
    });
    Ok(ListEntry {
        list: list.to_owned(),
        tenant,
        key_type,
        key,
        also,
        risk_level: text(raw.risk_level),
        tags: tags(raw.tags),
        valid_from,
        valid_to: valid_to.as_deref().map(epoch).transpose()?,
        list_version: None,
        id,
        source: text(raw.source),
        reason: text(raw.reason),
    })
}

/// The id of an entry without `entry_id`: the first 16 hex digits of the
/// SHA-256 over list, key type, key, tenant and start, so that it is stable
/// across reloads and never shows the key (a card range, a token) in clear.
/// The key type is part of it so that one key under two types stays two
/// entries.
pub fn generated_id(
    list: &str,
    key_type: &str,
    key: &str,
    tenant: Option<&str>,
    valid_from: Option<i64>,
) -> String {
    let from = valid_from.map_or_default(|s| s.to_string());
    let framed = [list, key_type, key, tenant.unwrap_or(""), &from].join("\0");
    decyra_sdk::sha256_hex(framed.as_bytes())[..16].to_owned()
}

type Fields = (String, String, Vec<(String, String)>);

/// The key fields of a row: `key` (under `key_type` or the list's key
/// type) first, then `keys` sorted by key type; each key type once.
fn key_fields(
    meta: &ListMeta,
    key_type: Option<String>,
    key: String,
    keys: Option<KeyFields>,
) -> Result<Fields, String> {
    let mut fields = Vec::new();
    if !key.trim().is_empty() {
        let key_type = (key_type.or_else(|| meta.key_type.clone()))
            .ok_or("no key_type, and the list declares none")?;
        fields.push((key_type, key));
    }
    let mut more = match keys {
        Some(KeyFields::Map(map)) => map.into_iter().collect(),
        Some(KeyFields::Joined(text)) => joined(&text)?,
        None => Vec::new(),
    };
    more.sort();
    for (key_type, key) in more {
        if key.trim().is_empty() {
            return Err(format!("keys: empty key for '{key_type}'"));
        }
        if fields.iter().any(|(t, _)| *t == key_type) {
            return Err(format!("keys: key type '{key_type}' twice"));
        }
        fields.push((key_type, key));
    }
    let mut fields = fields.into_iter();
    let (key_type, key) = fields.next().ok_or("empty key")?;
    Ok((key_type, key, fields.collect()))
}

/// `type=key|type=key`; a key may hold `=`, not `|`.
fn joined(text: &str) -> Result<Vec<(String, String)>, String> {
    (text.split('|').map(str::trim))
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once('=') {
            Some((t, k)) if !t.trim().is_empty() => Ok((t.trim().to_owned(), k.to_owned())),
            _ => Err(format!("keys: '{part}' is no type=key")),
        })
        .collect()
}

fn tags(tags: Option<Tags>) -> Vec<String> {
    match tags {
        Some(Tags::Joined(t)) => (t.split('|').map(str::trim))
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Tags::List(t)) => t,
        None => Vec::new(),
    }
}

/// An RFC 3339 time (`2026-01-01T00:00:00Z`) as epoch seconds.
pub fn epoch(text: &str) -> Result<i64, String> {
    text.trim()
        .parse::<jiff::Timestamp>()
        .map(jiff::Timestamp::as_second)
        .map_err(|_| format!("invalid time '{text}' (RFC 3339, e.g. 2026-01-01T00:00:00Z)"))
}
