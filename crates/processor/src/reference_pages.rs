//! The reference pages written from settings schemas
//! (`docs/reference/`): the store types and blocks of the linked modules,
//! and the classifier, matrix filter and fuzzy models — every key as the
//! code reads it, with its type, default and doc comment.

use std::fmt::Write as _;

use serde_json::{Map, Value};

#[cfg(feature = "scoring")]
mod forms;
#[cfg(feature = "scoring")]
use forms::{CLASSIFY_FORMS, QUERY_FORM, SHORT_FORM};

const REGENERATE: &str =
    "DECYRA_WRITE_DOCS=1 cargo test -p decyra-processor --test it reference_pages";

/// The pages: (file below `docs/reference/`, text).
pub fn pages() -> Vec<(&'static str, String)> {
    let schemas = decyra_sdk::Registry::linked().schemas();
    let stores = page(
        "Stores",
        "The store types a solution can name under `stores:` of `server.yaml` (or of a library): one section per \
         `type`, with the settings that type reads. Settings and secrets are written as `${setting:name}` and \
         `${secret:name}`, never as values.",
        "stores",
        &schemas["datasources"],
    );
    let blocks = page(
        "Blocks",
        "The blocks a step can be (`- sql: {…}`, `- profile_read: {…}`, …): one section per block, with the settings \
         it reads. How steps are written around them: [steps.md](steps.md).",
        "blocks",
        &schemas["nodes"],
    );
    let mut pages = vec![("stores.md", stores), ("blocks.md", blocks)];
    pages.extend(models());
    pages
}

fn head(title: &str, intro: &str) -> String {
    format!(
        "# {title}\n\n{intro}\n\nGenerated from the settings schemas of the code (their doc comments are the \
         descriptions). Do not edit; regenerate with `{REGENERATE}`.\n"
    )
}

fn page(title: &str, intro: &str, area: &str, schemas: &Value) -> String {
    let mut out = head(title, intro);
    let mut kinds: Vec<(&String, &Value)> = schemas.as_object().into_iter().flatten().collect();
    kinds.sort_by(|a, b| a.0.cmp(b.0));
    for (kind, schema) in kinds {
        let defs = schema.get("$defs").and_then(Value::as_object);
        section(&mut out, &format!("{area} › {kind}"), schema, defs);
    }
    out
}

/// A model page: the model's own keys, then one section per kind of entry
/// it holds (a classifier, a filter, a term, …), then `extra`.
#[cfg(feature = "scoring")]
fn model_page(title: &str, intro: &str, area: &str, schema: &Value, extra: &str) -> String {
    let mut out = head(title, intro);
    let defs = schema.get("$defs").and_then(Value::as_object);
    section(&mut out, area, schema, defs);
    let mut nested: Vec<(&String, &Value)> = defs
        .into_iter()
        .flatten()
        .filter(|(_, d)| d.get("properties").is_some())
        .collect();
    nested.sort_by(|a, b| a.0.cmp(b.0));
    for (name, def) in nested {
        section(&mut out, &format!("{area} › {name}"), def, defs);
    }
    out.push_str(extra);
    out
}

#[cfg(feature = "scoring")]
fn models() -> Vec<(&'static str, String)> {
    let classifier = model_page(
        "Classifier models",
        "The model of a `classify` block: classifiers that map an input value to a name, an index or a number by \
         exact values, wildcards and numeric ranges. Its keys, then each kind of entry.",
        "classifier",
        &decyra_models::classify::schema(),
        CLASSIFY_FORMS,
    );
    let filter = model_page(
        "Matrix filter models",
        "The model of a `matrix_filter` block: filters over the rows of a list, each with conditions and outputs \
         (aggregates of the rows that pass). Its keys, each kind of entry, then the query form.",
        "matrix filter",
        &decyra_models::matrix_filter::schema(),
        QUERY_FORM,
    );
    let fuzzy = model_page(
        "Fuzzy models",
        "The model of a `fuzzy` block: input variables with terms, rule bases, and output variables defuzzified to \
         a number (or degrees, or the fired terms). Its keys, then each kind of entry.",
        "fuzzy",
        &decyra_models::fuzzy::schema(),
        SHORT_FORM,
    );
    vec![
        ("classifier.md", classifier),
        ("matrix-filter.md", filter),
        ("fuzzy.md", fuzzy),
    ]
}

#[cfg(not(feature = "scoring"))]
fn models() -> Vec<(&'static str, String)> {
    Vec::new()
}

/// One section: heading, the schema's description, its keys as a table.
fn section(out: &mut String, heading: &str, schema: &Value, defs: Option<&Map<String, Value>>) {
    let _ = write!(out, "\n## `{heading}`\n\n");
    if let Some(about) = text(&schema["description"]) {
        let _ = writeln!(out, "{about}\n");
    }
    let properties = schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if properties.is_empty() {
        out.push_str("No settings.\n");
        return;
    }
    let required: Vec<&str> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    out.push_str("| Key | Type | Default | What it does | Example |\n|---|---|---|---|---|\n");
    for (name, p) in &properties {
        let default = match p.get("default") {
            Some(v) if !v.is_null() => format!("`{}`", cell(&v.to_string())),
            _ if required.contains(&name.as_str()) => "— (required)".into(),
            _ => "—".into(),
        };
        let example = (p["examples"].as_array().and_then(|e| e.first()))
            .map_or_else(|| "—".to_owned(), |e| format!("`{}`", cell(&e.to_string())));
        let about = text(&p["description"]).unwrap_or_else(|| "—".to_owned());
        let kind = cell(&kind_of(p, defs));
        let _ = writeln!(
            out,
            "| `{name}` | {kind} | {default} | {about} | {example} |"
        );
    }
}

/// A description as one line of a table cell (its first paragraph).
fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.split("\n\n").next()?.replace('\n', " ");
    Some(cell(text.trim()))
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// The type of a property, in words: a JSON type, the values of an enum,
/// the alternatives of `anyOf`/`oneOf`, or what a `$ref` names.
fn kind_of(p: &Value, defs: Option<&Map<String, Value>>) -> String {
    if let Some(named) = named_kind(p, defs) {
        return named;
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(alternatives) = p[key].as_array() {
            let mut kinds: Vec<String> = alternatives
                .iter()
                .map(|a| kind_of(a, defs))
                .filter(|k| k != "null")
                .collect();
            kinds.dedup();
            return kinds.join(" or ");
        }
    }
    match &p["type"] {
        Value::String(t) if t == "array" => match kind_of(&p["items"], defs).as_str() {
            "" | "any" => "list".into(),
            item => format!("list of {item}"),
        },
        Value::String(t) if t == "object" => "map".into(),
        Value::String(t) => t.clone(),
        Value::Array(ts) => ts
            .iter()
            .filter_map(Value::as_str)
            .filter(|t| *t != "null")
            .map(|t| match t {
                "array" => "list",
                "object" => "map",
                other => other,
            })
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "any".into(),
    }
}

/// A `$ref` (an entry described below, or what it stands for), an enum's
/// values or a constant; `None` for other schemas.
fn named_kind(p: &Value, defs: Option<&Map<String, Value>>) -> Option<String> {
    let quoted = |v: &Value| {
        format!(
            "`{}`",
            v.as_str().map_or_else(|| v.to_string(), str::to_owned)
        )
    };
    if let Some(r) = p["$ref"].as_str() {
        let name = r.rsplit('/').next().unwrap_or(r);
        return Some(match defs.and_then(|d| d.get(name)) {
            Some(d) if d.get("properties").is_some() => format!("{name} (below)"),
            Some(d) => kind_of(d, defs),
            None => name.to_owned(),
        });
    }
    if let Some(values) = p["enum"].as_array() {
        return Some(values.iter().map(quoted).collect::<Vec<_>>().join(", "));
    }
    p.get("const").map(quoted)
}
