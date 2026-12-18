//! The graph as JSON, Mermaid, Graphviz dot or a Markdown table; with a
//! focus only that resource or field and what is upstream and downstream.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use anyhow::{Result, bail};
use serde_json::Value;

use super::{Graph, Timings};

/// Fields an edge label shows before `+n`.
const LABEL_FIELDS: usize = 3;

pub fn render(
    graph: &Graph,
    format: &str,
    timings: Option<&Timings>,
    focus: Option<&str>,
) -> Result<String> {
    let focused = match focus {
        Some(name) => match graph.focus(name) {
            Some(found) => Some(found),
            None => bail!(
                "'{name}' is no resource, step or field of {}",
                graph.pipeline
            ),
        },
        None => None,
    };
    let shown: BTreeSet<usize> = match &focused {
        Some(f) => (["resource", "upstream", "downstream", "writtenBy", "readBy"].iter())
            .flat_map(|k| names(&f[*k]))
            .filter_map(|n| graph.index(&n))
            .collect(),
        None => (0..graph.resources.len()).collect(),
    };
    let mut json = graph.to_json(timings);
    Ok(match format {
        "json" => {
            if let Some(f) = focused {
                json["focus"] = f;
            }
            format!("{json:#}")
        }
        "mermaid" => mermaid(graph, &json, &shown),
        "dot" => dot(graph, &json, &shown),
        "markdown" => super::markdown::markdown(&json, focused.as_ref(), &shown, graph),
        other => bail!("--format {other}: mermaid, dot, json or markdown"),
    })
}

pub(super) fn names(value: &Value) -> Vec<String> {
    match value {
        Value::String(s) => vec![s.clone()],
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn label(fields: &Value) -> String {
    let all = names(fields);
    let mut text = all
        .iter()
        .take(LABEL_FIELDS)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if all.len() > LABEL_FIELDS {
        let _ = write!(text, " +{}", all.len() - LABEL_FIELDS);
    }
    text
}

fn id(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Sections in order of first use, each with its resources (shown ones).
fn sections<'a>(graph: &'a Graph, shown: &BTreeSet<usize>) -> Vec<(Option<&'a str>, Vec<usize>)> {
    let mut out: Vec<(Option<&str>, Vec<usize>)> = Vec::new();
    for &i in shown {
        let section = graph.resources[i].section.as_deref();
        match out.iter_mut().find(|(s, _)| *s == section) {
            Some((_, list)) => list.push(i),
            None => out.push((section, vec![i])),
        }
    }
    out
}

fn resource_text(json: &Value, i: usize) -> String {
    let r = &json["resources"][i];
    match r.get("ms") {
        Some(ms) => format!(
            "{}<br/>{} steps, {ms} ms",
            r["name"].as_str().unwrap_or_default(),
            r["steps"]
        ),
        None => format!(
            "{}<br/>{} steps",
            r["name"].as_str().unwrap_or_default(),
            r["steps"]
        ),
    }
}

fn critical(json: &Value) -> BTreeSet<String> {
    names(&json["criticalPath"]["resources"])
        .into_iter()
        .collect()
}

pub(super) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[derive(Clone, Copy)]
enum Kind {
    Reads,
    Possibly,
    Conflict,
}

/// The edges between shown resources: (from, to, kind, label).
fn lines(
    graph: &Graph,
    json: &Value,
    shown: &BTreeSet<usize>,
) -> Vec<(String, String, Kind, String)> {
    let visible = |n: &str| graph.index(n).is_some_and(|i| shown.contains(&i));
    let mut out = Vec::new();
    for e in json["edges"].as_array().into_iter().flatten() {
        let (a, b) = (text(&e["from"]), text(&e["to"]));
        if !visible(a) || !visible(b) {
            continue;
        }
        for (key, kind) in [("fields", Kind::Reads), ("possible", Kind::Possibly)] {
            if !names(&e[key]).is_empty() {
                out.push((id(a), id(b), kind, label(&e[key])));
            }
        }
    }
    for c in json["conflicts"].as_array().into_iter().flatten() {
        for pair in names(&c["resources"]).windows(2) {
            if pair.iter().all(|n| visible(n)) {
                out.push((
                    id(&pair[0]),
                    id(&pair[1]),
                    Kind::Conflict,
                    format!("writes {}", text(&c["field"])),
                ));
            }
        }
    }
    out
}

/// Each shown section with its resources, opened and closed by the format.
fn boxes(
    graph: &Graph,
    json: &Value,
    shown: &BTreeSet<usize>,
    out: &mut String,
    node: &dyn Fn(&str, String, &mut String),
    open: &dyn Fn(usize, &str, &mut String),
    close: &str,
) {
    for (n, (section, list)) in sections(graph, shown).into_iter().enumerate() {
        if let Some(section) = section {
            open(n, section, out);
        }
        for i in list {
            node(&graph.resources[i].name, resource_text(json, i), out);
        }
        if section.is_some() {
            out.push_str(close);
        }
    }
}

fn mermaid(graph: &Graph, json: &Value, shown: &BTreeSet<usize>) -> String {
    let mut out = String::from("flowchart TD\n");
    let node = |name: &str, label: String, out: &mut String| {
        let _ = writeln!(out, "    {}[\"{label}\"]", id(name));
    };
    let open = |n: usize, section: &str, out: &mut String| {
        let _ = writeln!(out, "  subgraph s{n}[\"{section}\"]");
    };
    boxes(graph, json, shown, &mut out, &node, &open, "  end\n");
    for (a, b, kind, label) in lines(graph, json, shown) {
        let arrow = match kind {
            Kind::Reads => "-->",
            Kind::Possibly => "-.->",
            Kind::Conflict => "==>",
        };
        let _ = writeln!(out, "  {a} {arrow}|\"{label}\"| {b}");
    }
    let crit: Vec<String> = critical(json).iter().map(|n| id(n)).collect();
    if !crit.is_empty() {
        out.push_str("  classDef critical stroke-width:3px\n");
        let _ = writeln!(out, "  class {} critical", crit.join(","));
    }
    out
}

fn dot(graph: &Graph, json: &Value, shown: &BTreeSet<usize>) -> String {
    let crit = critical(json);
    let mut out = String::from("digraph pipeline {\n  rankdir=TB;\n  node [shape=box];\n");
    let node = |name: &str, label: String, out: &mut String| {
        let bold = if crit.contains(name) {
            ", penwidth=3"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {} [label=\"{}\"{bold}];",
            id(name),
            label.replace("<br/>", "\\n")
        );
    };
    let open = |n: usize, section: &str, out: &mut String| {
        let _ = writeln!(out, "  subgraph cluster_{n} {{\n    label=\"{section}\";");
    };
    boxes(graph, json, shown, &mut out, &node, &open, "  }\n");
    for (a, b, kind, label) in lines(graph, json, shown) {
        let style = match kind {
            Kind::Reads => "",
            Kind::Possibly => ", style=dashed",
            Kind::Conflict => ", color=red",
        };
        let _ = writeln!(out, "  {a} -> {b} [label=\"{label}\"{style}];");
    }
    out.push_str("}\n");
    out
}
