//! Formula library functions in a library file: `functions: [{name,
//! params, returns, description, examples, formula | rhai | block}, …]`,
//! as the `functions` of a `formulas/*.json` file. Each library file's
//! functions compile to one such file under `decyra-compiled/formulas/`
//! (library = the file's `library:`, version = its `version:`).

use decyra_model::Code;
use serde_json::{Map, Value, json};

use crate::emit::{OUT_DIR, Writer};
use crate::fields::{At, Problems};
use crate::include::normal;

/// The functions of one library file.
pub(crate) struct Functions {
    /// The compiled file's path.
    pub file: String,
    /// The library file, as the solution names it.
    pub source: String,
    pub value: Value,
    /// The functions that lack what the catalog shows, as warnings.
    pub incomplete: Vec<decyra_model::Diagnostic>,
}

/// `functions:` of a library file named `name` (with its `version:`).
pub(crate) fn parse(
    root: &Map<String, Value>,
    name: &str,
    at: &At,
    out: &mut Vec<Functions>,
    p: &mut Problems,
) {
    let Some(functions) = root.get("functions") else {
        return;
    };
    let src = at.key("functions").src();
    if !functions.is_array() {
        let message = "functions: expected a list of functions, as in formulas/*.json";
        p.push(src.problem(Code::Authoring, message));
        return;
    }
    let version = match root.get("version") {
        Some(Value::String(v)) => v.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => "0.0.0".to_owned(),
    };
    let library = if name.is_empty() { "library" } else { name };
    let stem = at
        .doc
        .file
        .rsplit_once('.')
        .map_or(at.doc.file.as_str(), |(s, _)| s);
    let stem = normal(stem).unwrap_or_default();
    let stem = stem.trim_start_matches("../");
    let items = functions.as_array().map_or(&[][..], Vec::as_slice);
    let incomplete = (items.iter().enumerate())
        .filter_map(|(i, f)| incomplete(f, &at.key("functions").index(i)))
        .collect();
    out.push(Functions {
        file: format!("{OUT_DIR}/formulas/{stem}.json"),
        source: at.doc.file.clone(),
        value: json!({"library": library, "version": version, "functions": functions}),
        incomplete,
    });
}

/// The warning for a function that lacks `returns`, `blank` or the `type`
/// of a parameter (the loader fills in `any` and an empty text).
fn incomplete(function: &Value, at: &At) -> Option<decyra_model::Diagnostic> {
    let name = function.get("name").and_then(Value::as_str).unwrap_or("?");
    let mut missing: Vec<String> = Vec::new();
    if function.get("returns").is_none() {
        missing.push("returns".into());
    }
    let blank = function.get("blank").and_then(Value::as_str);
    if blank.is_none_or(|b| b.trim().is_empty()) {
        missing.push("blank".into());
    }
    let params = function.get("params").and_then(Value::as_array);
    for p in params
        .into_iter()
        .flatten()
        .filter(|p| p.get("type").is_none())
    {
        let param = p.get("name").and_then(Value::as_str).unwrap_or("?");
        missing.push(format!("the type of parameter '{param}'"));
    }
    if missing.is_empty() {
        return None;
    }
    let message = format!(
        "library function {name} has no {}: the formula catalog and the glossary show it",
        missing.join(", ")
    );
    Some(at.problem(Code::IncompleteLibraryFunction, message))
}

/// The warnings of all library function files.
pub(crate) fn warnings(all: &[Functions]) -> Vec<decyra_model::Diagnostic> {
    all.iter().flat_map(|f| f.incomplete.clone()).collect()
}

/// Writes the compiled function files.
pub(crate) fn write(all: &[Functions], w: &mut Writer) {
    for functions in all {
        let text = serde_json::to_string_pretty(&functions.value).unwrap_or_default();
        w.text(&functions.file, &format!("{text}\n"));
    }
}
