//! The command line of `decyra trace-diff` and its report for people.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::{Ignore, diff};

const USAGE: &str = "usage: decyra trace-diff <a.json> <b.json> [--json] [--all] [--strict] \
                     [--ignore <step.field glob>]… [--ignore-node <step glob>]…";

#[derive(Default)]
struct Args {
    files: Vec<String>,
    json: bool,
    all: bool,
    strict: bool,
    fields: Vec<String>,
    nodes: Vec<String>,
}

fn parse(args: &[String]) -> Result<Args> {
    let mut parsed = Args::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if let Some(glob) = arg.strip_prefix("--ignore=") {
            parsed.fields.push(glob.to_owned());
            continue;
        }
        if let Some(glob) = arg.strip_prefix("--ignore-node=") {
            parsed.nodes.push(glob.to_owned());
            continue;
        }
        let mut glob = |into: &mut Vec<String>| -> Result<()> {
            into.push(rest.next().context(USAGE)?.clone());
            Ok(())
        };
        match arg.as_str() {
            "--json" => parsed.json = true,
            "--all" => parsed.all = true,
            "--strict" => parsed.strict = true,
            "--ignore" => glob(&mut parsed.fields)?,
            "--ignore-node" => glob(&mut parsed.nodes)?,
            flag if flag.starts_with("--") => bail!("unknown option {flag}\n{USAGE}"),
            file => parsed.files.push(file.to_owned()),
        }
    }
    anyhow::ensure!(parsed.files.len() == 2, USAGE);
    Ok(parsed)
}

/// The command: prints the first differing step, how many more differ and
/// the steps of one side only (`--all`: every differing field of every
/// step; `--json`: the report of `diff`). Fails when a value differs, and
/// with `--strict` also when a step ran on one side only.
pub fn command(args: &[String]) -> Result<()> {
    let args = parse(args)?;
    let read = |file: &str| -> Result<Value> {
        let text = std::fs::read(Path::new(file)).with_context(|| format!("read {file}"))?;
        serde_json::from_slice(&text).with_context(|| format!("{file} is not JSON"))
    };
    let ignore = Ignore::new(&args.fields, &args.nodes)?;
    let report = diff(&read(&args.files[0])?, &read(&args.files[1])?, &ignore)?;
    if args.json {
        println!("{report:#}");
    } else {
        print!("{}", text(&report, args.all));
    }
    anyhow::ensure!(!report["first"].is_object(), "the runs differ");
    let one_sided = |key: &str| report[key].as_array().is_some_and(|s| !s.is_empty());
    let apart = one_sided("onlyA") || one_sided("onlyB");
    anyhow::ensure!(!(args.strict && apart), "steps ran on one side only");
    Ok(())
}

/// The report for people: the first difference with both values (`all`:
/// every differing field of every differing step), the names of the other
/// differing steps, then the steps of one side only.
pub fn text(report: &Value, all: bool) -> String {
    let mut out = match report["first"].as_object() {
        None => format!("no difference in {} steps\n", report["compared"]),
        Some(_) if all => every(report),
        Some(_) => {
            let first = &report["first"];
            let field = first["field"].as_str().unwrap_or_default();
            let mut out = format!("first difference at {}: {field}\n", heading(first));
            let _ = writeln!(
                out,
                "  a: {}\n  b: {}",
                shown(first, "a"),
                shown(first, "b")
            );
            let others: Vec<&str> = differing(report).skip(1).map(node).collect();
            if !others.is_empty() {
                let (count, names) = (others.len(), others.join(", "));
                let _ = writeln!(out, "{count} more steps differ: {names}");
            }
            out
        }
    };
    for (key, side) in [("onlyA", "a"), ("onlyB", "b")] {
        let steps: Vec<&str> = (report[key].as_array().into_iter().flatten())
            .map(node)
            .collect();
        if !steps.is_empty() {
            let _ = writeln!(out, "only in {side}: {}", steps.join(", "));
        }
    }
    out
}

/// Every differing step with all its fields, one line per field.
fn every(report: &Value) -> String {
    let mut out = String::new();
    for step in differing(report) {
        let _ = writeln!(out, "{}", heading(step));
        for field in step["fields"].as_array().into_iter().flatten() {
            let name = field["field"].as_str().unwrap_or_default();
            let (a, b) = (shown(field, "a"), shown(field, "b"));
            let _ = writeln!(out, "  {name}: a={a} b={b}");
        }
    }
    out
}

fn differing(report: &Value) -> impl Iterator<Item = &Value> {
    let others = report["others"].as_array().into_iter().flatten();
    std::iter::once(&report["first"])
        .filter(|f| f.is_object())
        .chain(others)
}

fn node(step: &Value) -> &str {
    step["node"].as_str().unwrap_or_default()
}

/// `step <i> '<node>' (<file>:<line>:<column>)`.
fn heading(step: &Value) -> String {
    let at = (step.get("index")).map_or("after the trace".to_owned(), |i| format!("step {i}"));
    let place = step.get("place").map_or(String::new(), |p| {
        let file = p["file"].as_str().unwrap_or_default();
        format!(" ({file}:{}:{})", p["line"], p["column"])
    });
    format!("{at} '{}'{place}", node(step))
}

fn shown(found: &Value, side: &str) -> String {
    found
        .get(side)
        .map_or("(missing)".to_owned(), Value::to_string)
}
