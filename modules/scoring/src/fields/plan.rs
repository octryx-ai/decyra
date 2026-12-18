//! What a step of the block `fields` declares, read at load time: the field
//! entries (name, paths, type) and the alias table. Every problem is a
//! load-time error that names the field.

use decyra_sdk::contract::ValueType;
use rustc_hash::FxHashMap;
use serde_json::Value;

use super::transforms::{Step, step};
use crate::json;
use crate::tables::{Fallible, Tables};

/// A dot path, split once at load: `user.email` → [`user`, `email`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Path(Vec<String>);

/// The type a field's value is converted to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Text,
    Number,
    Int,
    Bool,
}

/// One field entry of the step's `fields`.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub name: String,
    pub paths: Vec<Path>,
    pub kind: Kind,
    pub steps: Vec<Step>,
}

pub(crate) type Entries = Vec<Entry>;

/// Alternative paths by field name.
pub(crate) type Aliases = FxHashMap<String, Vec<Path>>;

impl Path {
    pub fn parts(&self) -> &[String] {
        &self.0
    }
}

/// The entries of `value` (a list or a table reference).
pub(crate) fn entries(v: &Value, tables: &Tables<'_, '_>) -> Fallible<Entries> {
    (json::list(v)?.iter().enumerate())
        .map(|(i, item)| entry(item, tables).map_err(|e| format!("entry {i}: {e}")))
        .collect()
}

fn entry(v: &Value, tables: &Tables<'_, '_>) -> Fallible<Entry> {
    only(v, &["name", "path", "type", "steps"], "an entry")?;
    let name = json::text(json::field(v, "name")?).map_err(|e| format!("name: {e}"))?;
    let at = |what: &str, e: String| format!("field '{name}': {what}: {e}");
    let paths = match v.get("path") {
        Some(p) => paths(p).map_err(|e| at("path", e))?,
        None => Vec::new(),
    };
    let kind = match v.get("type") {
        Some(t) => kind(t).map_err(|e| at("type", e))?,
        None => Kind::Text,
    };
    let steps = match v.get("steps") {
        Some(s) => steps(s, &name, tables)?,
        None => Vec::new(),
    };
    Ok(Entry {
        name,
        paths,
        kind,
        steps,
    })
}

/// The keys of a record argument that are known, and no others.
pub(crate) fn only(v: &Value, known: &[&str], what: &str) -> Fallible<()> {
    let map = v
        .as_object()
        .ok_or_else(|| format!("{what}: expected a record, found {}", ValueType::of(v)))?;
    for key in map.keys() {
        if !known.contains(&key.as_str()) {
            return Err(format!(
                "{what}: expected one of [{}], found '{key}'",
                known.join(", ")
            ));
        }
    }
    Ok(())
}

fn kind(v: &Value) -> Fallible<Kind> {
    match v.as_str() {
        Some("text") => Ok(Kind::Text),
        Some("number") => Ok(Kind::Number),
        Some("int") => Ok(Kind::Int),
        Some("bool") => Ok(Kind::Bool),
        _ => Err(format!(
            "expected one of [text, number, int, bool], found {v}"
        )),
    }
}

/// A dot path or a list of dot paths.
pub(super) fn paths(v: &Value) -> Fallible<Vec<Path>> {
    match v {
        Value::String(_) => Ok(vec![path(v)?]),
        Value::Array(items) => items.iter().map(path).collect(),
        _ => Err(format!("expected a path or a list of paths, found {v}")),
    }
}

pub(crate) fn path(v: &Value) -> Fallible<Path> {
    let text = json::text(v)?;
    let parts: Vec<String> = text.split('.').map(str::to_owned).collect();
    if parts.iter().any(String::is_empty) {
        return Err(format!("'{text}' has an empty part"));
    }
    Ok(Path(parts))
}

/// The alias table: field name → alternative paths.
pub(crate) fn aliases(v: &Value) -> Fallible<Aliases> {
    let map = v
        .as_object()
        .ok_or_else(|| format!("expected a map of field name to paths, found {v}"))?;
    map.iter()
        .map(|(name, p)| Ok((name.clone(), paths(p)?)))
        .collect()
}

/// The transforms of a field, in order.
fn steps(v: &Value, name: &str, tables: &Tables<'_, '_>) -> Fallible<Vec<Step>> {
    let items = json::list(v).map_err(|e| format!("field '{name}': steps: {e}"))?;
    (items.iter().enumerate())
        .map(|(i, item)| step(item, tables).map_err(|e| format!("field '{name}': step {i}: {e}")))
        .collect()
}
