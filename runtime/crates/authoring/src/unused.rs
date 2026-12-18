//! Warnings about the library: a formula set or resource that no stream
//! uses — directly, through another resource, or as the implementation of a
//! block of the library (`crate::role::used`; a formula call with `bind`
//! counts like any call) — and a library block nothing calls
//! (`crate::library_blocks::uses`, for all roles together). Entries of a shared folder (`shared:`) are left
//! to the project overview, since another server may use them.

use std::collections::BTreeSet;

use decyra_model::{Code, Diagnostic};
use serde_json::{Value, json};

use crate::compile::Parsed;
use crate::role::{Used, used};
use crate::source::Src;

/// The entries of the solution's own folder that no stream of the server
/// uses: resource keys and formula set names.
pub(crate) fn unused(parsed: &Parsed) -> Used {
    let all: BTreeSet<String> = parsed.streams.iter().map(|s| s.name.clone()).collect();
    let found = used(parsed, &all);
    let own = |src: &Src| !shared(parsed, &src.file);
    Used {
        resources: (parsed.library.resources.iter())
            .filter(|r| own(&r.src) && !found.resources.contains(&r.key()))
            .map(crate::library::Resource::key)
            .collect(),
        sets: (parsed.library.formula_sets.iter())
            .filter(|s| own(&s.src) && !found.sets.contains(&s.name))
            .map(|s| s.name.clone())
            .collect(),
    }
}

/// `unused-library-entry` for every own entry no stream uses; with a role
/// (and its streams) also for those only other roles use.
pub(crate) fn warnings(
    parsed: &Parsed,
    role: Option<(&str, &BTreeSet<String>)>,
) -> Vec<Diagnostic> {
    let none = unused(parsed);
    let of_role = role.map(|(name, streams)| (name, used(parsed, streams)));
    let mut out = Vec::new();
    for r in &parsed.library.resources {
        let key = r.key();
        let other = of_role
            .as_ref()
            .filter(|(_, u)| !u.resources.contains(&key));
        let role = other.map(|(name, _)| *name);
        out.extend(warning(
            parsed,
            ("resource", &key),
            &r.src,
            none.resources.contains(&key),
            role,
        ));
    }
    for s in &parsed.library.formula_sets {
        let other = of_role.as_ref().filter(|(_, u)| !u.sets.contains(&s.name));
        let role = other.map(|(name, _)| *name);
        out.extend(warning(
            parsed,
            ("formulaSet", &s.name),
            &s.src,
            none.sets.contains(&s.name),
            role,
        ));
    }
    let uses = crate::library_blocks::uses(parsed);
    for d in (parsed.library.defs.iter()).filter(|d| !uses.contains_key(&d.name)) {
        out.extend(warning(parsed, ("block", &d.name), &d.src, true, None));
    }
    out
}

/// The warning of an own entry (kind, name): no stream uses it, or the
/// role (`role`, which does not use it) does not.
fn warning(
    parsed: &Parsed,
    (kind, name): (&str, &str),
    src: &Src,
    unused: bool,
    role: Option<&str>,
) -> Option<Diagnostic> {
    if shared(parsed, &src.file) {
        return None;
    }
    let what = match kind {
        "resource" => "resource",
        "block" => "library block",
        _ => "formula set",
    };
    let (message, params) = if unused {
        let message = format!(
            "{what} '{name}' is not used by any stream (directly, through another resource or a block of the library); call it or remove it"
        );
        (message, json!({"kind": kind, "name": name}))
    } else {
        let role = role?;
        let message = format!("{what} '{name}' is not used by role '{role}' (only by other roles)");
        (message, json!({"kind": kind, "name": name, "role": role}))
    };
    Some(
        src.problem(Code::UnusedLibraryEntry, message)
            .with_params(params),
    )
}

/// The warnings of the server overview, as it shows problems.
pub(crate) fn overview(parsed: &Parsed, known: &crate::producers::Known) -> Vec<Value> {
    (warnings(parsed, None).iter())
        .chain(&crate::time_unit::warnings(known, None))
        .chain(&crate::include::warnings(parsed))
        .chain(&crate::functions::warnings(&parsed.library.functions))
        .map(crate::overview::problem)
        .collect()
}

/// The test pipelines (`resource-<label>-<version>`) of the shared folders'
/// resources that no stream of this server uses: a problem there is one of
/// a resource the server only loads (`decyra check` says so).
pub(crate) fn shared_unused_tests(parsed: &Parsed) -> BTreeSet<String> {
    let all: BTreeSet<String> = parsed.streams.iter().map(|s| s.name.clone()).collect();
    let found = used(parsed, &all);
    (parsed.library.resources.iter())
        .filter(|r| shared(parsed, &r.src.file) && !found.resources.contains(&r.key()))
        .map(|r| format!("resource-{}-{}", r.label, r.version.replace('.', "-")))
        .collect()
}

/// Whether `file` (as the solution names it) lies in a shared folder.
pub(crate) fn shared(parsed: &Parsed, file: &str) -> bool {
    (parsed.server.iter().flat_map(|s| &s.shared)).any(|(dir, _)| {
        file.strip_prefix(dir.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// The project's warnings: each server's (with its name), and the shared
/// entries no server of the project uses.
pub(crate) fn project(servers: Vec<Value>, shared: &[Value]) -> Vec<Value> {
    let mut out = servers;
    for entry in shared.iter().filter(|e| e["unused"] == true) {
        let (kind, what) = match entry["kind"].as_str() {
            Some("resource") => ("resource", "resource"),
            Some("formula_set") => ("formulaSet", "formula set"),
            _ => continue,
        };
        let name = entry["name"].as_str().unwrap_or_default();
        let message = format!(
            "{what} '{name}' of shared folder '{}' is not used by any server of the project",
            entry["folder"].as_str().unwrap_or_default()
        );
        out.push(
            json!({"code": Code::UnusedLibraryEntry.as_str(), "file": entry["source"]["file"],
                        "line": entry["source"]["line"], "column": entry["source"]["column"],
                        "message": message, "params": {"kind": kind, "name": name}}),
        );
    }
    out
}
