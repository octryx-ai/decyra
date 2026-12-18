//! Test suites in the bundle: a suite under `tests/` that includes others
//! is written expanded, one case per line, so a load problem of a case
//! points at the file it is written in; the cases of a resource come
//! inline or from the file its `tests:` names. Every case keeps where it
//! is written (`Lines::case`).

use std::collections::BTreeSet;

use decyra_model::Code;
use serde_json::Value;

use crate::compile::Parsed;
use crate::emit::{Writer, json};
use crate::fields::Problems;
use crate::include::Cases;
use crate::library::Resource;
use crate::out_stream::Env;
use crate::source::{Doc, Src};

/// The suites under `tests/`: where their cases are written, and those
/// that include others expanded; for a role (`selected`) only the suites
/// it keeps.
pub(crate) fn write(parsed: &Parsed, selected: Option<&BTreeSet<String>>, w: &mut Writer) {
    for suite in &parsed.tree.suites {
        for (name, cases) in &suite.places {
            w.cases(name, cases);
        }
        let Some(doc) = &suite.doc else {
            continue;
        };
        let docs = std::slice::from_ref(&doc.value);
        if selected.is_none_or(|s| crate::role::keeps_suites(parsed, docs, s)) {
            expanded(w, &suite.path, doc);
        }
    }
}

/// `doc` at `path`: each key on its line, the spec's keys too, each case
/// of `spec.cases` on its own line.
fn expanded(w: &mut Writer, path: &str, doc: &Doc) {
    let out = w.file(path);
    let Value::Object(top) = &doc.value else {
        return;
    };
    for (key, value) in top {
        let Value::Object(spec) = value else {
            out.field(0, key, value, Some(&doc.src(key)));
            continue;
        };
        if key != "spec" {
            out.field(0, key, value, Some(&doc.src(key)));
            continue;
        }
        out.line("spec:", Some(&doc.src(key)));
        for (key, value) in spec {
            let at = format!("spec.{key}");
            match value {
                Value::Array(cases) if key == "cases" && !cases.is_empty() => {
                    out.line("  cases:", Some(&doc.src(&at)));
                    for (i, case) in cases.iter().enumerate() {
                        let src = doc.src(&format!("{at}[{i}]"));
                        out.line(&format!("    - {}", json(case)), Some(&src));
                    }
                }
                _ => out.field(2, key, value, Some(&doc.src(&at))),
            }
        }
    }
}

/// The cases of suite `suite`; where each is written goes to `w`.
pub(crate) fn placed(suite: &str, cases: Cases, w: &mut Writer) -> Vec<Value> {
    let places: Vec<(String, Src)> = (cases.iter())
        .filter_map(|(case, src)| Some((case.get("name")?.as_str()?.to_owned(), src.clone())))
        .collect();
    w.cases(suite, &places);
    cases.into_iter().map(|(case, _)| case).collect()
}

/// The cases of `resource`, each with where it is written: inline, or
/// from the file `tests` names (`cases: […]`, includes expanded).
pub(crate) fn of_resource(resource: &Resource, env: &Env, p: &mut Problems) -> Option<Cases> {
    match resource.tests.as_ref()? {
        Value::Array(cases) => {
            let places = resource.case_places.iter().cloned();
            let fallback = std::iter::repeat(resource.src.clone());
            Some(cases.iter().cloned().zip(places.chain(fallback)).collect())
        }
        Value::String(path) => {
            let suffix = format!("/{path}");
            let found = (env.cases.get(path)).or_else(|| {
                (env.cases.iter())
                    .find(|(file, _)| file.ends_with(&suffix))
                    .map(|(_, cases)| cases)
            });
            match found {
                Some(cases) => Some(cases.clone()),
                None => from_file(resource, path, env, p),
            }
        }
        _ => {
            let message = format!(
                "resource '{}': tests: expected a list of cases or a file",
                resource.key()
            );
            p.push(resource.src.problem(Code::Authoring, message));
            None
        }
    }
}

/// The cases of a file the solution reads no other way (e.g. one of a
/// shared folder outside `library/`).
fn from_file(resource: &Resource, path: &str, env: &Env, p: &mut Problems) -> Option<Cases> {
    let Ok(text) = std::fs::read_to_string(env.root.join(path)) else {
        let message = format!(
            "tests '{path}' of resource '{}' is not in the solution",
            resource.key()
        );
        p.push(resource.src.problem(Code::MissingFile, message));
        return None;
    };
    let doc = crate::source::parse(path, &text, p)?;
    let Some(Value::Array(cases)) = doc.value.get("cases") else {
        p.push(
            doc.src("")
                .problem(Code::Authoring, "expected `cases: [...]`"),
        );
        return None;
    };
    let place = |i: usize| -> Src { doc.src(&format!("cases[{i}]")) };
    Some(
        (cases.iter().cloned().enumerate())
            .map(|(i, c)| (c, place(i)))
            .collect(),
    )
}
