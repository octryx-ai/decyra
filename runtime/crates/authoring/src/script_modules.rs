//! Script modules of the library: `modules: {rs: ./scripts/rs.rhai}` makes
//! `import "rs" as rs;` work in every script of the solution, as a
//! `kind: Script` named `rs` does. The compiled bundle gets that document;
//! a name another script of the solution already has (a `kind: Script`
//! document, a script step's generated name, another library entry) is a
//! problem at both places.

use decyra_model::Code;
use serde_json::{Map, Value};

use crate::compile::Parsed;
use crate::fields::{At, Problems, is_name, map};
use crate::out_stream::Scripts;
use crate::source::Src;

/// One module: its import name and its script file (bundle path).
pub(crate) struct Module {
    pub name: String,
    pub file: String,
    pub src: Src,
}

/// The entries of `modules:` of one library file, added to `out`.
pub(crate) fn parse(root: &Map<String, Value>, at: &At, out: &mut Vec<Module>, p: &mut Problems) {
    let Some(entries) = root.get("modules") else {
        return;
    };
    let at = at.key("modules");
    for (name, value) in map(entries, &at, p).into_iter().flatten() {
        let src = at.key(name).src();
        let file = value.as_str().filter(|f| is_script(f));
        let Some(file) = file.filter(|_| is_name(name) && !name.starts_with("decyra-")) else {
            let message = format!(
                "modules '{name}': expected a name of a-z, 0-9, '-', '_' (not starting with 'decyra-') and the path of a .rhai file"
            );
            p.push(src.problem(Code::Authoring, message));
            continue;
        };
        if let Some(first) = out.iter().find(|m| m.name == *name) {
            clash(name, &src, &first.src, p);
            continue;
        }
        out.push(Module {
            name: name.clone(),
            file: file.to_owned(),
            src,
        });
    }
}

/// Adds the modules to the scripts the bundle declares; a name taken by a
/// generated script or a `kind: Script` document of the solution is a
/// problem at both places, a missing file at the module.
pub(crate) fn add(parsed: &Parsed, scripts: &mut Scripts, p: &mut Problems) {
    let modules = &parsed.library.modules;
    if modules.is_empty() {
        return;
    }
    let documents = documents(parsed);
    for module in modules {
        if !parsed.root.join(&module.file).is_file() {
            let message = format!(
                "modules '{}': '{}' is not in the solution",
                module.name, module.file
            );
            p.push(module.src.problem(Code::MissingFile, message));
            continue;
        }
        if let Some((_, src)) = scripts.get(&module.name) {
            clash(&module.name, &module.src, src, p);
            continue;
        }
        if let Some((_, file, line)) = documents.iter().find(|(n, ..)| *n == module.name) {
            let doc = Src {
                file: file.clone(),
                line: *line,
                column: 1,
                within: None,
            };
            clash(&module.name, &module.src, &doc, p);
            continue;
        }
        let entry = (module.file.clone(), module.src.clone());
        scripts.insert(module.name.clone(), entry);
    }
}

/// One problem at each of the two places that name script `name`.
fn clash(name: &str, one: &Src, other: &Src, p: &mut Problems) {
    for (here, there) in [(one, other), (other, one)] {
        let (file, line, ..) = there.shown();
        let message = format!("script module '{name}' is also defined in {file}:{line}");
        p.push(here.problem(Code::Duplicate, message));
    }
}

/// The `kind: Script` documents among the solution's YAML files: (name,
/// file, line of the name).
fn documents(parsed: &Parsed) -> Vec<(String, String, usize)> {
    let mut found = Vec::new();
    let yaml = (parsed.tree.others.iter()).filter(|f| crate::source::is_yaml(f));
    for file in yaml {
        let Ok(text) = std::fs::read_to_string(parsed.root.join(file)) else {
            continue;
        };
        let docs = crate::source::documents(&text).unwrap_or_default();
        for doc in docs
            .iter()
            .filter(|d| d.get("kind") == Some(&"Script".into()))
        {
            let Some(name) = doc.pointer("/metadata/name").and_then(Value::as_str) else {
                continue;
            };
            found.push((name.to_owned(), file.clone(), line_of(&text, name)));
        }
    }
    found
}

/// The first line that names `name` after `name:` (1 when none does).
fn line_of(text: &str, name: &str) -> usize {
    let names = |line: &str| {
        line.split("name:").skip(1).any(|rest| {
            let rest = rest.trim_start().trim_start_matches(['"', '\'']);
            rest.strip_prefix(name).is_some_and(|after| {
                !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
        })
    };
    text.lines().position(names).map_or(1, |i| i + 1)
}

/// Whether `file` is a Rhai script (`.rhai`).
pub(crate) fn is_script(file: &str) -> bool {
    std::path::Path::new(file)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rhai"))
}
