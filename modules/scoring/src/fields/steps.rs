//! What a field of the block `fields` yields per event: the value at its
//! paths (the first record that has the path wins), its transforms in
//! order, and the conversion to the field's type. Absent stays absent.

use decyra_sdk::Table;
use rhai::{Dynamic, ImmutableString};
use serde_json::Value;

use super::plan::{Kind, Path};
use super::text::{self, DateFormat};
use super::transforms::Step;
use crate::tables::Fallible;

/// A value a field reads or a transform yields.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Val {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Val {
    /// The text form: text as it is, numbers as Python's `str()`, a
    /// boolean as `true` / `false`.
    pub fn text(&self) -> String {
        match self {
            Self::Text(t) => t.clone(),
            Self::Int(i) => i.to_string(),
            Self::Float(x) => decyra_sdk::py_repr(*x),
            Self::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        }
    }

    pub fn dynamic(&self) -> Dynamic {
        match self {
            Self::Text(t) => Dynamic::from(t.clone()),
            Self::Int(i) => Dynamic::from_int(*i),
            Self::Float(x) => Dynamic::from_float(*x),
            Self::Bool(b) => Dynamic::from_bool(*b),
        }
    }
}

/// The first record that has one of the paths, path by path in order.
pub(crate) fn find(paths: &[Path], records: &[Dynamic]) -> Option<Val> {
    paths
        .iter()
        .find_map(|path| records.iter().find_map(|record| at(record, path.parts())))
}

/// The scalar at a dot path of a record; `None` when a part is missing, is
/// no record, or the value is `()`, a record or a list.
fn at(record: &Dynamic, parts: &[String]) -> Option<Val> {
    let mut value = record.clone();
    for part in parts {
        value = field(&value, part)?;
    }
    scalar(&value)
}

/// `value[key]` of a record; `None` when it is no record or has no key.
fn field(value: &Dynamic, key: &str) -> Option<Dynamic> {
    if let Some(table) = value.read_lock::<Table>() {
        let found = table.slots().map(|_| table.get(key))?;
        return (!found.is_unit()).then_some(found);
    }
    let map = value.read_lock::<rhai::Map>()?;
    let found = map.get(key)?.clone();
    (!found.is_unit()).then_some(found)
}

fn scalar(value: &Dynamic) -> Option<Val> {
    if let Some(text) = value.read_lock::<ImmutableString>() {
        return Some(Val::Text(text.to_string()));
    }
    if let Ok(b) = value.as_bool() {
        return Some(Val::Bool(b));
    }
    if let Ok(i) = value.as_int() {
        return Some(Val::Int(i));
    }
    value.as_float().ok().map(Val::Float)
}

/// The transforms of a field in order.
pub(crate) fn apply(
    steps: &[Step],
    mut value: Option<Val>,
    records: &[Dynamic],
) -> Fallible<Option<Val>> {
    for step in steps {
        value = one(step, value, records)?;
    }
    Ok(value)
}

/// One transform: text transforms work on the text form of the value.
fn one(step: &Step, value: Option<Val>, records: &[Dynamic]) -> Fallible<Option<Val>> {
    let mapped = |f: &dyn Fn(&str) -> String| value.as_ref().map(|v| Val::Text(f(&v.text())));
    Ok(match step {
        Step::Trim => mapped(&|t| text::strip(t).to_owned()),
        Step::Lower => mapped(&|t| text::lower(t)),
        Step::Upper => mapped(&|t| text::upper(t)),
        Step::Left(n) => mapped(&|t| left(t, *n)),
        Step::Right(n) => mapped(&|t| last(t, *n)),
        Step::EmptyIsAbsent => value.filter(|v| !matches!(v, Val::Text(t) if t.is_empty())),
        Step::Default(d) => default(d, value),
        Step::Prefix(p) => mapped(&|t| format!("{p}{t}")),
        Step::Suffix(s) => mapped(&|t| format!("{t}{s}")),
        Step::StripPrefix(p) => mapped(&|t| t.strip_prefix(p.as_str()).unwrap_or(t).to_owned()),
        Step::Replace(map) => mapped(&|t| replace(t, map)),
        Step::ParseInt => value.and_then(|v| text::parse_int(&v.text())).map(Val::Int),
        Step::ParseFloat => value
            .and_then(|v| text::parse_float(&v.text()))
            .map(Val::Float),
        Step::Sha256(n) => mapped(&|t| text::sha256(t, *n)),
        Step::Join { sep, parts } => join(sep, parts, records),
        Step::DaysBefore { format, reference } => days_before(format, reference, value, records)?,
    })
}

/// The last `n` characters (an empty text for none).
fn last(text: &str, n: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// The first `n` characters (an empty text for none).
pub(crate) fn left(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// `default`: an absent value and an empty text become the literal.
fn default(literal: &Value, value: Option<Val>) -> Option<Val> {
    match value {
        None => scalar_of(literal),
        Some(Val::Text(t)) if t.is_empty() => scalar_of(literal),
        other => other,
    }
}

fn scalar_of(literal: &Value) -> Option<Val> {
    match literal {
        Value::String(t) => Some(Val::Text(t.clone())),
        Value::Bool(b) => Some(Val::Bool(*b)),
        Value::Number(n) => Some(
            n.as_i64()
                .map_or_else(|| Val::Float(n.as_f64().unwrap_or(f64::NAN)), Val::Int),
        ),
        _ => None,
    }
}

/// Every mapping in turn, in the order of the keys.
fn replace(text: &str, map: &[(String, String)]) -> String {
    map.iter().fold(text.to_owned(), |out, (from, to)| {
        out.replace(from.as_str(), to.as_str())
    })
}

/// The texts of the parts, joined; absent when a part is.
fn join(sep: &str, parts: &[Path], records: &[Dynamic]) -> Option<Val> {
    let texts: Option<Vec<String>> = parts
        .iter()
        .map(|part| find(std::slice::from_ref(part), records).map(|v| v.text()))
        .collect();
    texts.map(|texts| Val::Text(texts.join(sep)))
}

/// The whole days between the date of the value and the reference
/// timestamp (a path into the records); absent when the value is no date
/// of the format or the reference is missing.
fn days_before(
    format: &DateFormat,
    reference: &Path,
    value: Option<Val>,
    records: &[Dynamic],
) -> Fallible<Option<Val>> {
    let Some(date) = value.and_then(|v| format.millis(&v.text())) else {
        return Ok(None);
    };
    let Some(reference) = find(std::slice::from_ref(reference), records) else {
        return Ok(None);
    };
    Ok(Some(Val::Int(text::days_before(date, millis(&reference)?))))
}

/// A timestamp in milliseconds: a number, or a text read as one.
fn millis(value: &Val) -> Fallible<f64> {
    match value {
        Val::Int(i) => Ok(int_to_float(*i)),
        Val::Float(x) => Ok(*x),
        Val::Text(t) => {
            text::parse_float(t).ok_or_else(|| format!("reference '{t}' is not a number"))
        }
        Val::Bool(_) => Err("reference: expected a number, found a boolean".into()),
    }
}

/// The value converted to the field's type; absent stays absent.
pub(crate) fn convert(kind: Kind, value: Option<Val>) -> Fallible<Option<Val>> {
    let Some(value) = value else {
        return Ok(None);
    };
    Ok(Some(match kind {
        Kind::Text => Val::Text(value.text()),
        Kind::Number => Val::Float(number(&value)?),
        Kind::Int => Val::Int(int(&value)?),
        Kind::Bool => Val::Bool(boolean(&value)?),
    }))
}

#[allow(clippy::cast_precision_loss)]
fn int_to_float(i: i64) -> f64 {
    i as f64
}

/// Python's `float()` of a value; text that is none fails the step.
fn number(value: &Val) -> Fallible<f64> {
    match value {
        Val::Int(i) => Ok(int_to_float(*i)),
        Val::Float(x) => Ok(*x),
        Val::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Val::Text(t) => text::parse_float(t).ok_or_else(|| format!("'{t}' is not a number")),
    }
}

/// Python's `int()` of a value: a float loses its fraction, text that is
/// no integer fails the step.
#[allow(clippy::cast_possible_truncation)]
fn int(value: &Val) -> Fallible<i64> {
    match value {
        Val::Int(i) => Ok(*i),
        Val::Float(x) if x.is_finite() => Ok(x.trunc() as i64),
        Val::Float(x) => Err(format!("'{x}' is not an integer")),
        Val::Bool(b) => Ok(i64::from(*b)),
        Val::Text(t) => text::parse_int(t).ok_or_else(|| format!("'{t}' is not an integer")),
    }
}

/// A boolean: numbers by `!= 0`, text as `true` / `false`, `1` / `0`,
/// `yes` / `no`, `on` / `off` (any case); other text fails the step.
fn boolean(value: &Val) -> Fallible<bool> {
    Ok(match value {
        Val::Bool(b) => *b,
        Val::Int(i) => *i != 0,
        Val::Float(x) => *x != 0.0,
        Val::Text(t) => match text::strip(t).to_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" => false,
            _ => return Err(format!("'{t}' is not a boolean")),
        },
    })
}
