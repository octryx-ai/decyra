//! `server.yaml` becomes today's `kind: Datasource` (stores), `ListUse`,
//! `Plugin`, `Metrics` and `Listener` documents; named data, models and rule sets are
//! checked to be files of the solution.

use std::collections::BTreeSet;

use crate::shared::Root;

use decyra_model::Code;
use serde_json::{Value, json};

use crate::emit::{OUT_DIR, Writer};
use crate::fields::Problems;
use crate::server::{Named, Server};

/// With `stores`, only those stores (the ones a role's bundle uses).
pub(crate) fn write(
    server: &Server,
    root: &Root,
    stores: Option<&BTreeSet<String>>,
    w: &mut Writer,
    p: &mut Problems,
) {
    let file = format!("{OUT_DIR}/server.yaml");
    for (kind, entries) in [("Datasource", &server.stores), ("Plugin", &server.plugins)] {
        let wanted =
            |e: &&Named| kind != "Datasource" || stores.is_none_or(|s| s.contains(&e.name));
        for entry in entries.iter().filter(wanted) {
            if entry.value.is_object() {
                w.whole(&file, kind, &entry.name, &entry.value, &entry.src);
            } else {
                let message = format!("{}: expected its settings as a mapping", entry.name);
                p.push(entry.src.problem(Code::Authoring, message));
            }
        }
    }
    if let Some(lists) = &server.lists {
        let spec = match &lists.value {
            Value::Array(_) => json!({"lists": lists.value}),
            other => other.clone(),
        };
        w.whole(&file, "ListUse", "lists", &spec, &lists.src);
    }
    if let Some(metrics) = &server.metrics {
        let spec = match metrics.value.get("families") {
            Some(_) => metrics.value.clone(),
            None => json!({"families": metrics.value}),
        };
        w.whole(&file, "Metrics", &server.name, &spec, &metrics.src);
    }
    if let Some((http, spec)) = &server.http {
        w.whole(&file, "Listener", &server.name, spec, &http.src);
    }
    for entry in server
        .data
        .iter()
        .chain(&server.models)
        .chain(&server.rules)
    {
        files_exist(entry, root, p);
    }
}

/// Every file an entry names (`data/x.json`, `{rules: …, lists: …}`) is in
/// the solution; patterns with `*` are left to the block that reads them.
fn files_exist(entry: &Named, root: &Root, p: &mut Problems) {
    let paths: Vec<&str> = match &entry.value {
        Value::String(path) => vec![path.as_str()],
        Value::Object(settings) => ["file", "rules", "lists", "model", "packages"]
            .iter()
            .filter_map(|key| settings.get(*key).and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    };
    for path in paths.into_iter().filter(|p| !p.contains('*')) {
        if !root.join(path).is_file() {
            let message = format!("{}: file '{path}' is not in the solution", entry.name);
            p.push(entry.src.problem(Code::MissingFile, message));
        }
    }
}
