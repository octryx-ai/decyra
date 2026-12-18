//! The transforms a field of the block `fields` lists, read at load time:
//! one transform and its argument per entry. An unknown transform and an
//! argument of the wrong type are load-time errors.

use std::sync::Arc;

use decyra_sdk::contract::ValueType;
use serde_json::Value;

use super::plan::{Path, only, path};
use super::text::DateFormat;
use crate::json;
use crate::tables::{Fallible, Tables};

/// The transforms a field may list, in the order of the documentation.
const TRANSFORMS: [&str; 16] = [
    "trim",
    "lower",
    "upper",
    "left",
    "right",
    "default",
    "emptyIsAbsent",
    "prefix",
    "suffix",
    "replace",
    "stripPrefix",
    "join",
    "parseInt",
    "parseFloat",
    "sha256",
    "daysBefore",
];

/// The transforms that take no argument.
const BARE: [&str; 6] = [
    "trim",
    "lower",
    "upper",
    "emptyIsAbsent",
    "parseInt",
    "parseFloat",
];

/// One transform of a field, with its argument.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    Trim,
    Lower,
    Upper,
    Left(usize),
    Right(usize),
    Default(Value),
    EmptyIsAbsent,
    Prefix(String),
    Suffix(String),
    Replace(Arc<Vec<(String, String)>>),
    StripPrefix(String),
    Join { sep: String, parts: Vec<Path> },
    ParseInt,
    ParseFloat,
    Sha256(usize),
    DaysBefore { format: DateFormat, reference: Path },
}

/// One step: a text naming a transform without an argument, or a record of
/// exactly one transform and its argument.
pub(super) fn step(v: &Value, tables: &Tables<'_, '_>) -> Fallible<Step> {
    if let Some(name) = v.as_str() {
        return transform(name, &Value::Null, tables);
    }
    let map = v
        .as_object()
        .ok_or_else(|| format!("expected a transform, found {}", ValueType::of(v)))?;
    if map.len() != 1 {
        let keys: Vec<&str> = map.keys().map(String::as_str).collect();
        return Err(format!(
            "expected one transform, found keys [{}]",
            keys.join(", ")
        ));
    }
    let (name, argument) = map.iter().next().expect("one entry");
    transform(name, argument, tables)
}

fn transform(name: &str, argument: &Value, tables: &Tables<'_, '_>) -> Fallible<Step> {
    if !TRANSFORMS.contains(&name) {
        return Err(format!(
            "unknown transform '{name}'; expected one of [{}]",
            TRANSFORMS.join(", ")
        ));
    }
    if BARE.contains(&name) {
        return bare(name, argument);
    }
    with_argument(name, argument, tables)
}

/// A transform that takes an argument.
fn with_argument(name: &str, argument: &Value, tables: &Tables<'_, '_>) -> Fallible<Step> {
    Ok(match name {
        "left" => Step::Left(count(argument, name)?),
        "right" => Step::Right(count(argument, name)?),
        "default" => Step::Default(literal(argument)?),
        "prefix" => Step::Prefix(whole_text(name, argument)?),
        "suffix" => Step::Suffix(whole_text(name, argument)?),
        "stripPrefix" => Step::StripPrefix(whole_text(name, argument)?),
        "replace" => Step::Replace(replace(argument, tables)?),
        "join" => Step::Join {
            sep: member_text(argument, "sep")?.unwrap_or_default(),
            parts: parts(argument)?,
        },
        "sha256" => Step::Sha256(sha256(argument)?),
        _ => days_before(argument)?,
    })
}

/// A transform without an argument.
fn bare(name: &str, argument: &Value) -> Fallible<Step> {
    if !argument.is_null() {
        return Err(format!("'{name}' takes no argument, found {argument}"));
    }
    Ok(match name {
        "trim" => Step::Trim,
        "lower" => Step::Lower,
        "upper" => Step::Upper,
        "emptyIsAbsent" => Step::EmptyIsAbsent,
        "parseInt" => Step::ParseInt,
        _ => Step::ParseFloat,
    })
}

/// The argument of a transform that is one text.
fn whole_text(name: &str, argument: &Value) -> Fallible<String> {
    json::text(argument).map_err(|_| format!("'{name}': expected a text, found {argument}"))
}

/// A text member of a record argument, when it is set.
fn member_text(argument: &Value, key: &str) -> Fallible<Option<String>> {
    match argument.get(key) {
        None => Ok(None),
        Some(found) => json::text(found)
            .map(Some)
            .map_err(|_| format!("'{key}': expected a text, found {found}")),
    }
}

fn count(v: &Value, name: &str) -> Fallible<usize> {
    json::index(v).map_err(|_| format!("'{name}': expected a count, found {v}"))
}

/// A literal a `default` may be: text, number or boolean.
fn literal(v: &Value) -> Fallible<Value> {
    if v.is_string() || v.is_number() || v.is_boolean() {
        return Ok(v.clone());
    }
    Err(format!(
        "'default': expected a text, number or boolean, found {v}"
    ))
}

/// The `replace` mapping: a map of text to text, or a table reference.
fn replace(v: &Value, tables: &Tables<'_, '_>) -> Fallible<Arc<Vec<(String, String)>>> {
    let built = tables.each("fields-replace", v, mapping)?;
    Ok(Arc::clone(&built[0]))
}

fn mapping(v: &Value) -> Fallible<Vec<(String, String)>> {
    let map = v
        .as_object()
        .ok_or_else(|| format!("'replace': expected a map of text to text, found {v}"))?;
    map.iter()
        .map(|(from, to)| {
            let to = json::text(to)
                .map_err(|_| format!("'replace': '{from}' maps to {to}, expected a text"))?;
            Ok((from.clone(), to))
        })
        .collect()
}

/// The `parts` of a `join`: at least one path.
fn parts(v: &Value) -> Fallible<Vec<Path>> {
    only(v, &["sep", "parts"], "'join'")?;
    let items = json::list(json::field(v, "parts")?)
        .map_err(|_| "'join': parts: expected a list of paths".to_owned())?;
    if items.is_empty() {
        return Err("'join': parts needs at least one path".into());
    }
    items.iter().map(path).collect()
}

/// The `hex` length of a `sha256`: a count of at most 64.
fn sha256(v: &Value) -> Fallible<usize> {
    only(v, &["hex"], "'sha256'")?;
    let hex = count(json::field(v, "hex")?, "sha256: hex")?;
    if hex > 64 {
        return Err(format!("'sha256': hex is at most 64, found {hex}"));
    }
    Ok(hex)
}

/// The `daysBefore` argument: a date format and the path of the reference.
fn days_before(argument: &Value) -> Fallible<Step> {
    only(argument, &["format", "reference"], "'daysBefore'")?;
    let format = member_text(argument, "format")?.ok_or("daysBefore: needs 'format'")?;
    let reference = member_text(argument, "reference")?.ok_or("daysBefore: needs 'reference'")?;
    Ok(Step::DaysBefore {
        format: DateFormat::parse(&format).map_err(|e| format!("daysBefore: format: {e}"))?,
        reference: path(&Value::String(reference))
            .map_err(|e| format!("daysBefore: reference: {e}"))?,
    })
}
