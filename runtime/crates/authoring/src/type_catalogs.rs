//! Type catalogues of the library (`type_catalogs: {<name>: {<types>}}`,
//! the same forms as a set's `types`): a formula set takes one with
//! `types: {use: <name>}` (or a list of names). Each catalogue is written
//! once into the bundle (`decyra-compiled/type-catalogs/<name>.json`) and
//! the block names the files it uses (`typeCatalogs`); calc types the names
//! the set assigns, reads or outputs and does not declare. A scope takes the
//! set's catalogues for its local names.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::emit::OUT_DIR;
use crate::library::Library;

/// The bundle path of catalogue `name`.
fn path(name: &str) -> String {
    format!("{OUT_DIR}/type-catalogs/{name}.json")
}

/// Every catalogue of the library as a bundle file.
pub(crate) fn files(lib: &Library, files: &mut BTreeMap<String, String>) {
    for catalogue in &lib.type_catalogs {
        let text = serde_json::to_string(&catalogue.value).unwrap_or_default();
        files.insert(path(&catalogue.name), text);
    }
}

/// `types.use` of a `formula` block's settings as `typeCatalogs`, in order
/// (the first catalogue that types a name gives its type).
pub(crate) fn resolve(lib: &Library, body: &mut Map<String, Value>) -> Result<(), String> {
    if body.get("set").is_some_and(scope_uses) {
        return Err(
            "types: a scope takes the set's type catalogues; `use` belongs to the set's `types`"
                .into(),
        );
    }
    let Some(Value::Object(types)) = body.get_mut("types") else {
        return Ok(());
    };
    let Some(used) = types.remove("use") else {
        return Ok(());
    };
    let names: Vec<&str> = match &used {
        Value::String(name) => vec![name.as_str()],
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        _ => return Err("types: `use` names a type catalogue or lists several".into()),
    };
    let mut paths = Vec::new();
    for name in names {
        if !lib.type_catalogs.iter().any(|c| c.name == name) {
            return Err(format!(
                "types: no type catalogue '{name}' in the library (type_catalogs:)"
            ));
        }
        paths.push(Value::String(path(name)));
    }
    if types.is_empty() {
        body.remove("types");
    }
    body.insert("typeCatalogs".into(), Value::Array(paths));
    Ok(())
}

/// Whether a scope in `set` (at any depth) writes `types: {use: …}`.
fn scope_uses(set: &Value) -> bool {
    match set {
        Value::Array(items) => items.iter().any(scope_uses),
        Value::Object(map) => {
            let own = (map.get("scope").and_then(|s| s.get("types")))
                .is_some_and(|t| t.get("use").is_some());
            own || map.values().any(scope_uses)
        }
        _ => false,
    }
}
