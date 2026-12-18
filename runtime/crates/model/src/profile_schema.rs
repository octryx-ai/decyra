//! The layout of a profile schema file, shared by the profile module, the
//! authoring overview and the workbench. A profile type is either its fields
//! (`{"<field>": {"type": …}}`) or documented: `{description, key, expire,
//! timeUnit, fields}`. Documentation keys of a type and of a field are kept
//! for readers and ignored by every computation; lifetimes and age limits
//! (`expire`, `maxAge`, `crowded`, `perGroup`) are options the profile
//! module computes with (docs/concepts/profiles.md).

use serde_json::{Map, Value, json};

/// The documentation keys of a field as written, and their names in the
/// overview: `rs` is a note on where the field comes from.
const FIELD_DOCS: [(&str, &str); 6] = [
    ("description", "description"),
    ("rs", "sourceNote"),
    ("columns", "columns"),
    ("written by", "writtenBy"),
    ("housekeeping", "housekeeping"),
    ("outcome", "outcome"),
];

/// The older documentation key of a field, read as its description.
const DOC: &str = "doc";

/// Options of a documented type beside `description`, `key` and `fields`.
pub const TYPE_OPTIONS: [&str; 2] = ["expire", "timeUnit"];

/// Age limits of a field, shown in the overview under `limits`.
pub const FIELD_LIMITS: [&str; 3] = ["maxAge", "crowded", "perGroup"];

/// An option key as compared: case, spaces, `_` and `-` do not count, so
/// `timeUnit`, `time_unit` and `Time Unit` are the same option.
pub fn canonical(key: &str) -> String {
    key.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Option `name` of `map` in any accepted spelling: `(as written, value)`.
pub fn option<'a>(map: &'a Map<String, Value>, name: &str) -> Option<(&'a String, &'a Value)> {
    let name = canonical(name);
    map.iter().find(|(key, _)| canonical(key) == name)
}

/// A problem in a schema: the key path where it lies (`card.fields.hist`,
/// as the YAML source map names it) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub message: String,
}

impl Problem {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

/// Whether profile type `profile` is written documented, its fields under
/// `fields:`. A `fields` that is itself a field (it has a text `type`)
/// keeps the older form.
pub fn is_documented(profile: &Value) -> bool {
    profile.as_object().and_then(documented).is_some()
}

fn documented(map: &Map<String, Value>) -> Option<&Map<String, Value>> {
    let fields = map.get("fields")?.as_object()?;
    (!fields.get("type").is_some_and(Value::is_string)).then_some(fields)
}

/// The fields of profile type `profile`: under `fields:` when documented,
/// otherwise the type's own keys.
pub fn fields(profile: &Value) -> Option<&Map<String, Value>> {
    let map = profile.as_object()?;
    Some(documented(map).unwrap_or(map))
}

/// The keys of documented type `name` beside `fields`: `description` and
/// `key`, both text; any other key is unknown.
pub fn check_type(name: &str, profile: &Value) -> Result<(), Problem> {
    let Some(map) = profile.as_object().filter(|m| documented(m).is_some()) else {
        return Ok(());
    };
    for (key, value) in map {
        let at = || format!("{name}.{key}");
        match key.as_str() {
            "fields" => {}
            "description" | "key" if value.is_string() => {}
            "description" | "key" => {
                return Err(Problem::new(
                    at(),
                    format!("profile '{name}': {key} must be text"),
                ));
            }
            _ if TYPE_OPTIONS.iter().any(|o| canonical(o) == canonical(key)) => {}
            _ => {
                let message = format!(
                    "profile '{name}': unknown key '{key}' (a profile type has description, key, expire, timeUnit and fields)"
                );
                return Err(Problem::new(at(), message));
            }
        }
    }
    Ok(())
}

/// Takes the documentation keys out of field spec `spec` and checks their
/// shape; what stays is the field for the computation.
pub fn take_docs(spec: &mut Map<String, Value>) -> Result<(), String> {
    for key in [DOC, "description", "rs", "housekeeping", "outcome"] {
        match spec.remove(key) {
            None | Some(Value::String(_)) => {}
            Some(_) => return Err(format!("{key} must be text")),
        }
    }
    if let Some(written) = spec.remove("written by") {
        let events = written
            .as_object()
            .ok_or("written by must map events to texts")?;
        for (event, says) in events {
            texts(says).map_err(|e| format!("written by '{event}': {e}"))?;
        }
    }
    if let Some(columns) = spec.remove("columns") {
        let columns = columns
            .as_object()
            .ok_or("columns must map column names to their description")?;
        for (column, about) in columns {
            let about = (about.as_object()).ok_or_else(|| {
                format!("column '{column}' must be an object, e.g. {{type, from}}")
            })?;
            for (key, says) in about {
                texts(says).map_err(|e| format!("column '{column}' {key}: {e}"))?;
            }
        }
    }
    Ok(())
}

/// A text or a list of texts.
fn texts(value: &Value) -> Result<(), String> {
    match value {
        Value::String(_) => Ok(()),
        Value::Array(list) if list.iter().all(Value::is_string) => Ok(()),
        _ => Err("must be a text or a list of texts".into()),
    }
}

/// What a reader shows of profile type `profile`: `description`, `key`
/// (both `null` when not written), `expire` and `timeUnit` when written,
/// and per field its name, type, documentation keys (`sourceNote` for
/// `rs`, `writtenBy` for `written by`), `expire` and `limits` as written.
pub fn describe(profile: &Value) -> Value {
    let map = profile.as_object().filter(|m| documented(m).is_some());
    let doc = |key: &str| map.and_then(|m| m.get(key)).cloned();
    let fields: Vec<Value> = (fields(profile).into_iter().flatten())
        .filter(|(_, spec)| spec.is_object())
        .map(|(name, spec)| field(name, spec))
        .collect();
    let mut out = json!({"description": doc("description"), "key": doc("key"), "fields": fields});
    for name in TYPE_OPTIONS {
        if let Some((_, value)) = map.and_then(|m| option(m, name)) {
            out[name] = value.clone();
        }
    }
    out
}

fn field(name: &str, spec: &Value) -> Value {
    let mut out = json!({"name": name, "type": spec.get("type")});
    for (key, shown) in FIELD_DOCS {
        if let Some(value) = spec.get(key) {
            out[shown] = value.clone();
        }
    }
    if out.get("description").is_none()
        && let Some(doc) = spec.get(DOC)
    {
        out["description"] = doc.clone();
    }
    let Some(spec) = spec.as_object() else {
        return out;
    };
    if let Some((_, expire)) = option(spec, "expire") {
        out["expire"] = expire.clone();
    }
    let limits: Map<String, Value> = (FIELD_LIMITS.iter())
        .filter_map(|name| option(spec, name).map(|(_, v)| ((*name).to_owned(), v.clone())))
        .collect();
    if !limits.is_empty() {
        out["limits"] = Value::Object(limits);
    }
    out
}
