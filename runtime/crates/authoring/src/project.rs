//! A project of several servers at a glance: the folder holds no
//! `server.yaml` itself, but servers below it do (`servers/<name>/`, each
//! with its own `server.yaml`, sharing folders with `shared:`). The
//! overview puts their overviews side by side: per server its roles,
//! streams and stores; the resources and stores of shared folders with the
//! servers and streams that use them; every profile schema with the servers
//! (and streams) that write and read it, and every profile type with the
//! steps (server, stream, step) that write, read or may touch it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use decyra_model::Diagnostic;
use serde_json::{Value, json};

use crate::source::{SERVER_FILE, collect};

/// The project overview, or `None` when no server lies below `root`.
pub(crate) fn overview(root: &Path) -> Result<Option<Value>, Vec<Diagnostic>> {
    let servers = servers(root);
    if servers.is_empty() {
        return Ok(None);
    }
    let mut out = Project::default();
    let mut files = Vec::new();
    for path in &servers {
        let found = crate::overview::server(&root.join(path))?;
        out.add(path, &found);
        files.push((
            path.clone(),
            crate::include::shared_files(&root.join(path))?,
        ));
    }
    let unreferenced = crate::include::project_unreferenced(&files);
    out.warnings
        .extend(unreferenced.iter().map(crate::overview::problem));
    let index = std::fs::read_to_string(root.join("project.yaml")).ok();
    let index = index.and_then(|text| crate::source::parse("project.yaml", &text, &mut Vec::new()));
    let shared = shared(out.shared);
    Ok(Some(json!({
        "project": index.map(|doc| doc.value),
        "servers": out.servers, "profiles": profiles(out.profiles),
        "profileTypes": types(out.types),
        "problems": out.problems,
        "warnings": crate::unused::project(out.warnings, &shared), "shared": shared,
    })))
}

/// The folders below `root` (relative) that hold a `server.yaml`.
fn servers(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    if collect(root, "", &mut files).is_err() {
        return Vec::new();
    }
    let suffix = format!("/{SERVER_FILE}");
    (files.iter())
        .filter_map(|f| f.strip_suffix(&suffix))
        .filter(|dir| !dir.split('/').any(|part| part == crate::emit::OUT_DIR))
        .map(str::to_owned)
        .collect()
}

#[derive(Default)]
struct Project {
    servers: Vec<Value>,
    /// (shared folder, kind, name) → its place and the servers and
    /// streams using it.
    shared: BTreeMap<(String, String, String), (Value, Vec<Value>)>,
    /// (schema, store) → (writers, readers) as `{server, stream}`, and the
    /// steps that choose the type at run time.
    profiles: BTreeMap<(String, String), [Vec<Value>; 3]>,
    /// (schema, store, type) → writers, readers, candidates as steps, and
    /// the type's documentation (the first server's).
    types: BTreeMap<(String, String, String), TypeEntry>,
    problems: Vec<Value>,
    warnings: Vec<Value>,
}

impl Project {
    fn add(&mut self, path: &str, found: &Value) {
        let name = (found.pointer("/server/name").cloned()).unwrap_or(json!(path));
        let list = |key: &str| found[key].as_array().cloned().unwrap_or_default();
        let streams: Vec<Value> = (list("streams").iter()).map(|s| stream(path, s)).collect();
        let stores: Vec<Value> = (list("stores").iter())
            .map(|s| json!({"name": s["name"], "source": shift(path, &s["source"])}))
            .collect();
        self.servers.push(
            json!({"name": name, "path": path, "title": found.pointer("/server/title"),
                   "task": found.pointer("/server/task"), "budgetMs": found.pointer("/server/budgetMs"),
                   "http": found.pointer("/server/http"), "roles": found["roles"], "streams": streams, "stores": stores}),
        );
        for entry in list("library") {
            self.share(
                path,
                &name,
                ("resource", &entry["key"]),
                &entry["source"],
                &entry["usedBy"],
            );
        }
        for entry in list("formulaSets") {
            let at = ("formula_set", &entry["name"]);
            self.share(path, &name, at, &entry["source"], &entry["consumers"]);
        }
        for store in list("stores") {
            let users =
                (store["usedBy"].as_array().into_iter().flatten()).map(|s| json!({"stream": s}));
            let users = Value::Array(users.collect());
            self.share(
                path,
                &name,
                ("store", &store["name"]),
                &store["source"],
                &users,
            );
        }
        self.profiles_of(&name, &list("profiles"));
        self.types_of(&name, &list("profileTypes"));
        self.problems.extend(with_server(&name, &found["problems"]));
        self.warnings.extend(with_server(&name, &found["warnings"]));
    }

    fn profiles_of(&mut self, server: &Value, profiles: &[Value]) {
        for profile in profiles {
            let key = (text(&profile["schema"]), text(&profile["store"]));
            let entry = self.profiles.entry(key).or_default();
            let of = |role: &str| {
                (profile[role].as_array().into_iter().flatten())
                    .map(|s| json!({"server": server, "stream": s}))
            };
            entry[0].extend(of("writers"));
            entry[1].extend(of("readers"));
            entry[2].extend(with_server(server, &profile["unresolved"]));
        }
    }

    fn types_of(&mut self, server: &Value, types: &[Value]) {
        for found in types {
            let key = (
                text(&found["schema"]),
                text(&found["store"]),
                text(&found["type"]),
            );
            let (steps, _) = self.types.entry(key).or_insert_with(|| {
                let doc = DOCS.map(|k| (k.to_owned(), found[k].clone()));
                (Default::default(), Value::Object(doc.into_iter().collect()))
            });
            for (i, role) in ["writers", "readers", "candidates"].iter().enumerate() {
                steps[i].extend(with_server(server, &found[*role]));
            }
        }
    }

    /// An entry (kind, name) whose source lies outside the server's folder
    /// belongs to a shared folder: note who uses it.
    fn share(
        &mut self,
        path: &str,
        server: &Value,
        (kind, name): (&str, &Value),
        source: &Value,
        users: &Value,
    ) {
        let file = text(&source["file"]);
        if !file.starts_with("../") {
            return;
        }
        let file = normal(&Path::new(path).join(&file));
        let folder = (file.parent()).map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let folder =
            (folder.rfind("/library")).map_or(folder.clone(), |at| folder[..at].to_owned());
        let place = json!({"file": file.to_string_lossy(), "line": source["line"]});
        let (_, entry) = (self.shared.entry((folder, kind.to_owned(), text(name))))
            .or_insert_with(|| (place, Vec::new()));
        let streams = (users.as_array().into_iter().flatten())
            .map(|u| u.get("stream").cloned().unwrap_or(Value::Null));
        entry.extend(streams.map(|stream| json!({"server": server, "stream": stream})));
        if !entry.iter().any(|u| &u["server"] == server) {
            entry.push(json!({"server": server, "stream": null}));
        }
    }
}

const STREAM_FIELDS: [&str; 10] = [
    "name",
    "title",
    "trigger",
    "summary",
    "roles",
    "channel",
    "budgetMs",
    "runs",
    "entrypoint",
    "tenants",
];

/// The fields of a server's stream the project overview carries, its
/// `source` relative to the project folder.
fn stream(path: &str, found: &Value) -> Value {
    let mut fields: serde_json::Map<String, Value> = STREAM_FIELDS
        .iter()
        .map(|key| ((*key).to_owned(), found[*key].clone()))
        .collect();
    fields.insert("source".to_owned(), shift(path, &found["source"]));
    Value::Object(fields)
}

/// The shared entries; a resource or formula set no stream of any server
/// uses is `unused`.
fn shared(found: BTreeMap<(String, String, String), (Value, Vec<Value>)>) -> Vec<Value> {
    (found.into_iter())
        .map(|((folder, kind, name), (source, users))| {
            let mut servers: Vec<&Value> = users.iter().map(|u| &u["server"]).collect();
            servers.dedup();
            let streams: Vec<&Value> = users.iter().filter(|u| !u["stream"].is_null()).collect();
            let unused = kind != "store" && streams.is_empty();
            json!({"folder": folder, "kind": kind, "name": name, "source": source,
                   "servers": servers, "usedBy": streams, "unused": unused})
        })
        .collect()
}

/// Steps of a server's overview with the server's name.
fn with_server(server: &Value, steps: &Value) -> Vec<Value> {
    (steps.as_array().into_iter().flatten())
        .map(|step| {
            let mut step = step.clone();
            step["server"] = server.clone();
            step
        })
        .collect()
}

/// Writers, readers and candidates of a profile type, and its documentation.
type TypeEntry = ([Vec<Value>; 3], Value);

/// What a profile type of the overview says about itself.
const DOCS: [&str; 3] = ["description", "key", "fields"];

fn types(found: BTreeMap<(String, String, String), TypeEntry>) -> Vec<Value> {
    (found.into_iter())
        .map(|((schema, store, name), ([writers, readers, candidates], mut doc))| {
            let mut entry = json!({"schema": schema, "store": store, "type": name,
                                   "writers": writers, "readers": readers, "candidates": candidates});
            for key in DOCS {
                entry[key] = doc[key].take();
            }
            entry
        })
        .collect()
}

fn profiles(found: BTreeMap<(String, String), [Vec<Value>; 3]>) -> Vec<Value> {
    let servers = |list: &[Value]| {
        let mut names: Vec<&Value> = list.iter().map(|u| &u["server"]).collect();
        names.dedup();
        json!(names)
    };
    (found.into_iter())
        .map(|((schema, store), [writers, readers, unresolved])| {
            json!({"schema": schema, "store": store, "writerServers": servers(&writers),
                   "readerServers": servers(&readers), "writers": writers, "readers": readers,
                   "unresolved": unresolved})
        })
        .collect()
}

/// A place of a server's overview, relative to the project.
fn shift(path: &str, source: &Value) -> Value {
    let mut source = source.clone();
    let file = normal(&Path::new(path).join(text(&source["file"])));
    source["file"] = json!(file.to_string_lossy());
    source
}

/// `a/b/../c` → `a/c`, without touching the disk.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::Normal(name) => out.push(name),
            _ => {}
        }
    }
    out
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}
