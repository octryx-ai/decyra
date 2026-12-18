//! The library: `processor_resources` under `library/`, each a versioned,
//! reusable list of processors that streams call with `resource:`. A
//! resource is inlined where it is called: its steps keep their names (the
//! fields they write), so scripts read them as before (`nodes.<name>`).

use decyra_model::Code;
use decyra_model::steps::version_fits;
use serde_json::Value;

use crate::fields::{At, Problems, is_name, known_keys, map, text, texts};
use crate::procs::Proc;
use crate::source::{Doc, Src};

const KEYS: [&str; 10] = [
    "section",
    "label",
    "version",
    "title",
    "description",
    "reads",
    "writes",
    "processors",
    "steps",
    "tests",
];

/// The keys of a library file; one of the last seven is needed (beside
/// them only `version`, the version of the file's `functions`).
pub(crate) const SECTIONS: [&str; 8] = [
    "library",
    "processor_resources",
    "formula_sets",
    "type_catalogs",
    "stores",
    "blocks",
    "functions",
    "modules",
];

pub(crate) struct Resource {
    pub library: String,
    pub label: String,
    /// `1`, `1.2` or `1.2.0`.
    pub version: String,
    pub title: Option<String>,
    /// The phase of its steps (`section:`), unless a step says its own.
    pub section: Option<String>,
    pub reads: Option<Vec<String>>,
    pub writes: Option<Vec<String>>,
    pub procs: Vec<Proc>,
    /// Inline cases, or the path of a file with `cases:`.
    pub tests: Option<Value>,
    /// Where each inline case is written.
    pub case_places: Vec<Src>,
    pub src: Src,
}

impl Resource {
    /// `label@version`, as calls and traces name it.
    pub fn key(&self) -> String {
        format!("{}@{}", self.label, self.version)
    }
}

#[derive(Default)]
pub(crate) struct Library {
    pub resources: Vec<Resource>,
    /// Named settings of the `formula` block (`formula_sets:`), called with
    /// `formula: <name>`.
    pub formula_sets: Vec<crate::server::Named>,
    /// Named type catalogues (`type_catalogs:`), used with `types: {use: …}`.
    pub type_catalogs: Vec<crate::server::Named>,
    /// The `version` a formula set gives itself (for people; not a setting
    /// of the block), by set.
    pub set_versions: std::collections::BTreeMap<String, String>,
    /// Where each entry of a formula set is written (`set:`, in order), by
    /// set: a formula problem names its entry.
    pub set_entries: std::collections::BTreeMap<String, Vec<(String, Src)>>,
    /// Every formula of the formula sets and functions, where it is written.
    pub formula_texts: Vec<crate::set_entries::FormulaText>,
    /// Stores several servers share (`stores:`); a `server.yaml` takes one
    /// by name (`stores: {<name>: <shared store>}`).
    pub stores: Vec<crate::server::Named>,
    /// Blocks implemented by a resource (`blocks:`), see `crate::blocks`.
    pub blocks: Vec<crate::server::Named>,
    /// Named settings of a built-in block (`blocks: {<name>: {fuzzy: …}}`),
    /// called as a step (`block: <name>`) or from scripts and formulas
    /// (`BLOCK("<name>", …)`), see `crate::library_blocks`.
    pub defs: Vec<crate::library_blocks::Def>,
    /// Formula library functions (`functions:`), one entry per file.
    pub functions: Vec<crate::functions::Functions>,
    /// Script modules (`modules: {<name>: <file>}`), imported by name.
    pub modules: Vec<crate::script_modules::Module>,
    /// Directories that hold a closed unit (a `calc.yaml` and a `functions.yaml`
    /// beside it): that unit's functions are scoped to its own steps.
    pub unit_dirs: std::collections::BTreeSet<String>,
}

impl Library {
    /// The resource a call names: the version it asks for, or the only one.
    pub fn find(&self, label: &str, version: Option<&str>) -> Result<&Resource, String> {
        let found: Vec<&Resource> = (self.resources.iter())
            .filter(|r| r.label == label)
            .filter(|r| version.is_none_or(|want| version_fits(want, &r.version)))
            .collect();
        match (found.as_slice(), version) {
            ([one], _) => Ok(one),
            ([], _) => Err(format!(
                "no resource '{label}{}' in the library",
                version.map_or_else(String::new, |v| format!("@{v}"))
            )),
            (_, None) => Err(format!(
                "resource '{label}' has several versions; name one, e.g. '{}'",
                found[0].key()
            )),
            (_, Some(want)) => Err(format!(
                "resource '{label}@{want}' fits several versions; name it exactly"
            )),
        }
    }
}

pub(crate) fn parse(doc: &Doc, library: &mut Library, p: &mut Problems) {
    let at = At::root(doc);
    let Some(root) = map(&doc.value, &at, p) else {
        return;
    };
    if root.contains_key("cases") && !root.contains_key("processor_resources") {
        return; // the cases of a resource (`tests: library/…`)
    }
    let keys: Vec<&str> = SECTIONS.iter().copied().chain(["version"]).collect();
    known_keys(root, &keys, &at, p);
    let name = text(root, "library", &at, p).unwrap_or_default();
    sections(root, &name, &at, library, p);
    named(root, "type_catalogs", &at, &mut library.type_catalogs, p);
    crate::functions::parse(root, &name, &at, &mut library.functions, p);
    crate::set_entries::function_texts(root.get("functions"), &at, &mut library.formula_texts);
    crate::script_modules::parse(root, &at, &mut library.modules, p);
    let at = at.key("processor_resources");
    let Some(items) = root.get("processor_resources").and_then(Value::as_array) else {
        if !SECTIONS[2..].iter().any(|k| root.contains_key(*k)) {
            p.push(at.problem(Code::Authoring, "expected `processor_resources: [...]`"));
        }
        return;
    };
    for (i, item) in items.iter().enumerate() {
        if let Some(resource) = resource(&name, item, &at.index(i), p) {
            if library.resources.iter().any(|r| r.key() == resource.key()) {
                let message = format!("resource '{}' is defined twice", resource.key());
                p.push(resource.src.problem(Code::Duplicate, message));
                continue;
            }
            library.resources.push(resource);
        }
    }
}

/// `formula_sets` (a set's `version` is kept aside), `stores` and
/// `blocks` (in library `name` unless they say; named block settings
/// apart).
fn sections(
    root: &serde_json::Map<String, Value>,
    name: &str,
    at: &At,
    library: &mut Library,
    p: &mut Problems,
) {
    let first = library.formula_sets.len();
    named(root, "formula_sets", at, &mut library.formula_sets, p);
    for set in &mut library.formula_sets[first..] {
        let at = at.key("formula_sets").key(&set.name).key("set");
        let entries: Vec<(String, Src)> = match set.value.get("set") {
            Some(Value::Object(map)) => {
                for (k, v) in map {
                    if let Value::String(text) = v {
                        library
                            .formula_texts
                            .push(crate::set_entries::FormulaText::at(&at.key(k), text));
                    }
                }
                map.keys().map(|k| (k.clone(), at.key(k).src())).collect()
            }
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                crate::set_entries::list(items, &at, &mut out);
                crate::set_entries::texts(items, &at, &mut library.formula_texts);
                out
            }
            _ => Vec::new(),
        };
        library.set_entries.insert(set.name.clone(), entries);
        let version = set.value.as_object_mut().and_then(|s| s.remove("version"));
        if let Some(version) = version {
            let version = (version.as_str()).map_or_else(|| version.to_string(), str::to_owned);
            library.set_versions.insert(set.name.clone(), version);
        }
    }
    named(root, "stores", at, &mut library.stores, p);
    let first = library.blocks.len();
    named(root, "blocks", at, &mut library.blocks, p);
    crate::library_blocks::split(library, first, p);
    for block in &mut library.blocks[first..] {
        if let Value::Object(spec) = &mut block.value {
            let library = Value::String(name.to_owned());
            spec.entry("library").or_insert(library);
        }
    }
}

fn resource(library: &str, value: &Value, at: &At, p: &mut Problems) -> Option<Resource> {
    let item = map(value, at, p)?;
    known_keys(item, &KEYS, at, p);
    let Some(label) = text(item, "label", at, p).filter(|l| is_name(l) && !l.contains('@')) else {
        p.push(at.problem(
            Code::Authoring,
            "label: expected a name of a-z, 0-9, '-', '_'",
        ));
        return None;
    };
    let version = match item.get("version") {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(v)) => v.clone(),
        _ => {
            p.push(at.key("version").problem(
                Code::Authoring,
                format!("resource '{label}': expected a version like 1 or 1.2.0"),
            ));
            return None;
        }
    };
    Some(Resource {
        library: library.to_owned(),
        title: text(item, "title", at, p),
        section: text(item, "section", at, p),
        reads: crate::steps::with_stream(item, texts(item, "reads", at, p)),
        writes: texts(item, "writes", at, p),
        procs: crate::steps::resource_procs(item, &label, at, p),
        tests: item.get("tests").cloned(),
        case_places: (item
            .get("tests")
            .and_then(Value::as_array)
            .into_iter()
            .flatten())
        .enumerate()
        .map(|(i, _)| at.key("tests").index(i).src())
        .collect(),
        src: at.src(),
        label,
        version,
    })
}

/// A mapping section of named entries (each a mapping), added to `out`; a
/// name defined twice across the library is a problem.
fn named(
    root: &serde_json::Map<String, Value>,
    key: &str,
    at: &At,
    out: &mut Vec<crate::server::Named>,
    p: &mut Problems,
) {
    let Some(entries) = root.get(key) else {
        return;
    };
    let at = at.key(key);
    for (name, value) in map(entries, &at, p).into_iter().flatten() {
        let src = at.key(name).src();
        if !value.is_object() || out.iter().any(|s| s.name == *name) {
            let message = format!("{key} '{name}': expected one mapping per name in the library");
            p.push(src.problem(Code::Authoring, message));
            continue;
        }
        let value = value.clone();
        out.push(crate::server::Named {
            name: name.clone(),
            value,
            src,
        });
    }
}
