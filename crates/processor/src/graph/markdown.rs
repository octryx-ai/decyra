//! The graph as Markdown: the critical path, the focus, a table of the
//! resources, the fields written twice and the reads no text names.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde_json::Value;

use super::Graph;
use super::render::{label, names, text};

pub(super) fn markdown(
    json: &Value,
    focus: Option<&Value>,
    shown: &BTreeSet<usize>,
    graph: &Graph,
) -> String {
    let mut out = format!("# Pipeline `{}`\n\n", graph.pipeline);
    let path = names(&json["criticalPath"]["resources"]).join(" → ");
    let c = &json["criticalPath"];
    let _ = match c.get("ms") {
        Some(ms) => writeln!(
            out,
            "Critical path: {path} ({ms} ms of {} ms in a row)\n",
            c["sequentialMs"]
        ),
        None => writeln!(out, "Critical path: {path} ({} steps)\n", c["steps"]),
    };
    if let Some(f) = focus {
        let (up, down) = (
            names(&f["upstream"]).join(", "),
            names(&f["downstream"]).join(", "),
        );
        let _ = writeln!(
            out,
            "Focus `{}` ({}): upstream {up}; downstream {down}\n",
            text(&f["focus"]),
            text(&f["kind"])
        );
    }
    table(json, shown, &mut out);
    lists(json, &mut out);
    out
}

/// The fields written twice and the reads no text names.
fn lists(json: &Value, out: &mut String) {
    let conflicts = json["conflicts"].as_array().cloned().unwrap_or_default();
    if !conflicts.is_empty() {
        out.push_str("\n| Field written twice | Resources (in order) |\n|---|---|\n");
        for c in conflicts {
            let _ = writeln!(
                out,
                "| {} | {} |",
                text(&c["field"]),
                names(&c["resources"]).join(" → ")
            );
        }
    }
    let unknown = json["unknown"].as_array().cloned().unwrap_or_default();
    if !unknown.is_empty() {
        out.push_str("\nReads the texts do not name:\n\n");
        for u in unknown {
            let _ = writeln!(
                out,
                "- `{}` ({}): {}",
                text(&u["step"]),
                text(&u["resource"]),
                text(&u["why"])
            );
        }
    }
}

/// The resources as a table: section, steps, time, lane, what each reads
/// from whom (`?`: possibly), what it can run with.
fn table(json: &Value, shown: &BTreeSet<usize>, out: &mut String) {
    out.push_str("| Resource | Section | Steps | ms | Lane | Reads from | Can run with |\n|---|---|---|---|---|---|---|\n");
    for &i in shown {
        let r = &json["resources"][i];
        let reads: Vec<String> = (r["readsFrom"].as_array().into_iter().flatten())
            .map(|e| {
                let mut fields = names(&e["fields"]);
                fields.extend(names(&e["possible"]).into_iter().map(|f| format!("{f}?")));
                format!("{} ({})", text(&e["resource"]), label(&Value::from(fields)))
            })
            .collect();
        let ms = r.get("ms").map_or_else(String::new, ToString::to_string);
        let _ = writeln!(
            out,
            "| {} | {} | {} | {ms} | {} | {} | {} |",
            text(&r["name"]),
            text(&r["section"]),
            r["steps"],
            r["lane"],
            reads.join("; "),
            names(&r["canRunWith"]).join(", ")
        );
    }
}
