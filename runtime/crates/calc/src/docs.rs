//! The registry as documentation (`docs/formula/functions.md`) and as a
//! machine-readable catalog (`docs/formula/catalog.json`, the workbench's
//! `/catalog/formulas`). Both are generated; a test fails when the
//! committed files differ.

use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::registry::{Arity, CATEGORIES, Function, Impl, Origin};

/// Operators, binding tightest first.
const OPERATORS: [(&str, &str); 12] = [
    ("-x", "negation (unary, binds tightest: `-2^2` is 4)"),
    ("^", "power"),
    ("*", "multiplication"),
    ("/", "division; always a decimal (`7 / 2` is 3.5)"),
    ("+", "addition"),
    ("-", "subtraction"),
    (
        "&",
        "joins text; numbers in decimal, booleans as TRUE / FALSE",
    ),
    ("=", "equal (not assignment); blank equals only blank"),
    ("<>", "not equal"),
    ("<", "less; numbers with numbers, text with text"),
    ("<=", "less or equal"),
    (">, >=", "greater, greater or equal"),
];

const VERSION: u64 = 1;

/// Function name → the places of a bundle that call it.
pub type Usage = std::collections::BTreeMap<String, Vec<String>>;

/// The places a catalog entry lists; the count says how many there are.
const PLACES: usize = 20;

/// The catalog of `functions` (platform first, then libraries), each with
/// `usedBy` (`count`, the first places) where `usage` names it.
pub fn catalog_used(functions: &[&Function], usage: &Usage) -> Value {
    let operators: Vec<Value> = (OPERATORS.iter())
        .map(|(op, text)| json!({"operator": op, "description": text}))
        .collect();
    json!({
        "catalog": "decyra-formula",
        "version": VERSION,
        "language": {
            "values": "numbers (12, 1.5), text in double quotes (\"\" is one quote), TRUE / FALSE, blank (a missing value)",
            "paths": "event.a.b, meta.a, nodes.<step>.a or <step>.a; a missing field is blank; names bound by LET, LAMBDA or a formula set are read the same way",
            "functionNames": "any case",
            "operators": operators,
            "setOptions": {
                "numbers": ["strict", "nan"],
                "compare": ["strict", "loose"],
                "divideByZero": ["error", "nan", "zero"],
                "types": ["int", "float", "text", "bool", "category", "matrix"]
            }
        },
        "categories": categories(functions),
        "functions": functions.iter().map(|f| entry(f, usage.get(&f.name))).collect::<Vec<_>>(),
    })
}

fn categories(functions: &[&Function]) -> Vec<String> {
    let mut out: Vec<String> = CATEGORIES.iter().map(|c| (*c).to_owned()).collect();
    for f in functions {
        if !out.contains(&f.category) {
            out.push(f.category.clone());
        }
    }
    out
}

fn entry(f: &Function, used: Option<&Vec<String>>) -> Value {
    let params: Vec<Value> = (f.params.iter())
        .map(|p| {
            let mut v = json!({"name": p.name, "type": p.ty.name()});
            let (kind, extra) = match &p.arity {
                Arity::Required => ("required", None),
                Arity::Optional(default) => ("optional", Some(("default", json!(default)))),
                Arity::Variadic => ("variadic", None),
                Arity::Rest => ("rest", None),
                Arity::Lambda(names) => ("lambda", Some(("lambdaParams", json!(names)))),
            };
            v["kind"] = json!(kind);
            if let Some((key, value)) = extra {
                v[key] = value;
            }
            v
        })
        .collect();
    let (origin, library) = match &f.origin {
        Origin::Platform => ("platform", Value::Null),
        Origin::Library(name) => ("library", json!(name)),
    };
    let examples: Vec<Value> = (f.examples.iter())
        .map(|e| json!({"formula": e.formula, "result": e.result}))
        .collect();
    let mut out = json!({
        "name": f.name, "category": f.category, "signature": f.signature(),
        "params": params, "returns": f.returns.name(), "blank": f.blank,
        "description": f.description, "examples": examples,
        "implementation": implementation(f), "origin": origin, "library": library,
        "version": f.version, "scope": f.scope,
    });
    if let Some(places) = used {
        let first: Vec<&String> = places.iter().take(PLACES).collect();
        out["usedBy"] = json!({"count": places.len(), "places": first});
    }
    out
}

fn implementation(f: &Function) -> Value {
    let mut v = match &f.implementation {
        Impl::Native(name) => json!({"kind": "native", "function": name}),
        Impl::NativeList(name) => json!({"kind": "native", "function": name, "arguments": "list"}),
        Impl::Special(_, rhai) => json!({"kind": "compiled", "rhai": rhai}),
        Impl::Rhai(body) => json!({"kind": "rhai", "body": body}),
        Impl::Formula(body) => json!({"kind": "formula", "body": body}),
        Impl::Block(name) => json!({"kind": "block", "block": name}),
        Impl::Set(body) => {
            json!({"kind": "set", "body": serde_json::from_str::<Value>(body).unwrap_or_default()})
        }
    };
    if let Some(method) = f.in_place {
        v["inPlace"] = json!(method);
    }
    v
}

/// The functions as Markdown, by category.
pub fn markdown(functions: &[&Function]) -> String {
    let mut out = String::from(
        "# Formula functions\n\n\
         Generated from the function registry (`modules/formula/src/registry/`); do not edit.\n\
         Regenerate with `DECYRA_WRITE_DOCS=1 cargo test -p decyra-module-formula --test it docs`.\n\
         The machine-readable form is `catalog.json` next to this file. How to write formulas and\n\
         formula sets: `README.md`.\n",
    );
    for category in categories(functions) {
        let members: Vec<&&Function> = functions
            .iter()
            .filter(|f| f.category == category)
            .collect();
        if members.is_empty() {
            continue;
        }
        let _ = write!(out, "\n## {category}\n");
        for f in members {
            section(&mut out, f);
        }
    }
    out
}

/// A bundle's glossary as Markdown files: `functions` (its library's, or
/// the platform's) one file per category, each function with where the
/// bundle calls it, and an index (`index.md`) of the categories.
pub fn glossary(
    title: &str,
    intro: &str,
    functions: &[&Function],
    usage: &Usage,
    cases: &[(String, String)],
) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut index = format!("# {title}\n\n{intro}\n\n| Category | Functions |\n|---|---|\n");
    for category in categories(functions) {
        let members: Vec<&&Function> = functions
            .iter()
            .filter(|f| f.category == category)
            .collect();
        if members.is_empty() {
            continue;
        }
        let names: Vec<String> = members.iter().map(|f| format!("`{}`", f.name)).collect();
        let _ = writeln!(
            index,
            "| [{category}]({category}.md) | {} |",
            names.join(", ")
        );
        let mut out = format!("# {title}: {category}\n\n[All categories](index.md)\n");
        for f in members {
            section(&mut out, f);
            covered(&mut out, f, cases);
            used_in(&mut out, usage.get(&f.name));
        }
        files.push((format!("{category}.md"), out));
    }
    files.insert(0, ("index.md".to_owned(), index));
    files
}

/// The saved cases a function names as its evidence (`tests:`): how many and
/// in which suites, never what they hold.
fn covered(out: &mut String, f: &Function, cases: &[(String, String)]) {
    if f.tests.is_empty() {
        return;
    }
    let matched: Vec<&(String, String)> = (cases.iter())
        .filter(|(s, c)| f.tests.iter().any(|p| crate::coverage::matches(p, s, c)))
        .collect();
    let mut suites: Vec<&str> = matched.iter().map(|(s, _)| s.as_str()).collect();
    suites.dedup();
    let _ = writeln!(
        out,
        "\n**Covered by** {} saved cases ({})",
        matched.len(),
        suites.join(", ")
    );
}

fn used_in(out: &mut String, places: Option<&Vec<String>>) {
    let Some(places) = places else {
        out.push_str("\n**Used in:** nothing in this bundle\n");
        return;
    };
    let _ = write!(out, "\n**Used in** ({}):", places.len());
    for p in places.iter().take(PLACES) {
        let _ = write!(out, " `{p}`");
    }
    if places.len() > PLACES {
        let _ = write!(out, " and {} more", places.len() - PLACES);
    }
    out.push('\n');
}

fn section(out: &mut String, f: &Function) {
    let _ = write!(
        out,
        "\n### {}\n\n`{}` → {}\n\n{}\n",
        f.name,
        f.signature(),
        f.returns.name(),
        f.description
    );
    if !f.params.is_empty() {
        out.push_str("\n| Parameter | Type | Kind |\n|---|---|---|\n");
        for p in &f.params {
            let kind = match &p.arity {
                Arity::Required => "required".to_owned(),
                Arity::Optional(default) => format!("optional, default `{default}`"),
                Arity::Variadic => "one or more".to_owned(),
                Arity::Rest => "zero or more".to_owned(),
                Arity::Lambda(names) => format!("LAMBDA({}, …)", names.join(", ")),
            };
            let _ = writeln!(out, "| `{}` | {} | {kind} |", p.name, p.ty.name());
        }
    }
    let _ = write!(out, "\n**Blank:** {}\n", f.blank);
    if !f.examples.is_empty() {
        out.push_str("\n| Example | Result |\n|---|---|\n");
        for e in &f.examples {
            let _ = writeln!(out, "| `{}` | `{}` |", e.formula, e.result);
        }
    }
    let source = match &f.origin {
        Origin::Platform => "platform".to_owned(),
        Origin::Library(name) => format!("library `{name}`"),
    };
    let _ = write!(out, "\n*{source}, version {}*\n", f.version);
}
