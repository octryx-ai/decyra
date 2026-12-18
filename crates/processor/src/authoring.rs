//! Solutions in the authoring form (`server.yaml`, streams, library;
//! `decyra_authoring`): `decyra check` and `decyra test` compile them into a
//! private temporary bundle and run on that, with problems pointing back
//! into the authoring files; `decyra compile` writes the bundle, `decyra
//! model` prints the stream model. The runtime itself serves bundles only.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::runtime::Runtime;

/// Numbers the temporary folders: the clock may repeat within a
/// microsecond, the count does not.
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A compiled solution on disk; the directory goes away with it.
pub struct Compiled {
    dir: PathBuf,
    lines: decyra_authoring::Lines,
    warnings: Vec<Value>,
    shared_functions: std::collections::BTreeSet<String>,
    /// Test pipelines of shared resources no stream of the server uses.
    shared_unused: std::collections::BTreeSet<String>,
}

impl Compiled {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The function libraries of shared folders (`library:` names).
    pub fn shared_functions(&self) -> &std::collections::BTreeSet<String> {
        &self.shared_functions
    }

    /// What the solution should look at, as `/check` reports problems;
    /// they never fail a check.
    pub fn warnings(&self) -> &[Value] {
        &self.warnings
    }

    /// Each failing case of `report` names where it is written (in an
    /// included file, with the `include` it came from).
    pub fn place_cases(&self, report: &mut crate::test_report::TestReport) {
        for case in &mut report.cases {
            let (Some(failure), Some(src)) = (
                case.failure.as_mut(),
                self.lines.case(&case.suite, &case.case),
            ) else {
                continue;
            };
            let (file, line, _, from) = src.shown();
            let from = from.map(|f| format!(", included from {f}"));
            let from = from.unwrap_or_default();
            let _ = write!(failure, " (case at {file}:{line}{from})");
        }
    }

    /// `decyra test --update`: the actual values of the failing cases written
    /// into their authoring files under `root` as the new expected values.
    pub fn update_cases(
        &self,
        root: &Path,
        report: &crate::test_report::TestReport,
    ) -> Result<crate::test_update::Updated> {
        let mut done = crate::test_update::Updated::default();
        for case in report.cases.iter().filter(|c| c.failure.is_some()) {
            match self.lines.case(&case.suite, &case.case) {
                Some(src) if !case.updates.is_empty() => {
                    let (file, line, ..) = src.shown();
                    crate::test_update::write(root, file, line, &case.updates, &mut done)
                        .with_context(|| format!("update {file}"))?;
                }
                _ => done.missed.push(format!(
                    "{} / {}: {}",
                    case.suite,
                    case.case,
                    case.failure.as_deref().unwrap_or_default()
                )),
            }
        }
        Ok(done)
    }

    /// Problems of the compiled bundle, placed in the authoring files.
    pub fn remap(&self, problems: Vec<Value>) -> Vec<Value> {
        problems
            .into_iter()
            .map(|p| hinted(&self.shared_unused, remap(&self.lines, p)))
            .collect()
    }
}

impl Drop for Compiled {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `dir` compiled when it is in the authoring form; `None` for a bundle.
/// Authoring problems are a `LoadError` with their places.
pub fn compile(dir: &Path) -> Result<Option<Compiled>> {
    compile_role(dir, None)
}

/// As `compile`; with `role` only that role's streams and what they use.
pub fn compile_role(dir: &Path, role: Option<&str>) -> Result<Option<Compiled>> {
    if !decyra_authoring::is_authoring(dir) {
        return Ok(None);
    }
    let compiled = decyra_authoring::compile(dir, role)
        .map_err(|diagnostics| decyra_model::LoadError { diagnostics })?;
    let nanos = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .unwrap_or_default()
        .as_nanos();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out = std::env::temp_dir().join(format!(
        "decyra-compiled-{nanos}-{n}-{}",
        std::process::id()
    ));
    let mut written = Compiled {
        dir: out,
        lines: compiled.lines.clone(),
        warnings: (compiled.warnings.iter())
            .map(crate::workbench::diagnostic)
            .collect(),
        shared_functions: compiled.shared_functions.clone(),
        shared_unused: compiled.shared_unused.clone(),
    };
    decyra_authoring::write(dir, &compiled, &written.dir)
        .with_context(|| format!("write the compiled bundle to {}", written.dir.display()))?;
    #[cfg(feature = "formula")]
    written.warnings.extend(crate::glossary::unused_functions(
        &written.dir,
        &compiled.shared_functions,
    ));
    #[cfg(feature = "formula")]
    written
        .warnings
        .extend(crate::glossary::untyped_reads(&written.dir));
    Ok(Some(written))
}

/// The problems, warnings and notes (`redundant-type`) of the bundle or solution at
/// `dir`, as `/check` reports them; only a solution has warnings and notes.
pub async fn check(rt: &Runtime, dir: &Path) -> Result<(Vec<Value>, Vec<Value>, Vec<Value>)> {
    let compiled = match compile(dir) {
        Ok(compiled) => compiled,
        Err(error) => return Ok((crate::workbench::problems(&error), Vec::new(), Vec::new())),
    };
    let warnings = compiled.as_ref().map(|c| c.warnings.clone());
    #[cfg(feature = "formula")]
    let notes = crate::glossary::redundant_types(compiled.as_ref().map(Compiled::dir));
    #[cfg(not(feature = "formula"))]
    let notes = Vec::new();
    let target = compiled.as_ref().map_or(dir, Compiled::dir);
    let prepared = rt.prepare(target, false).await?;
    let problems = rt.check(target).await;
    drop(prepared);
    rt.collect_artifacts(Some(target)).await;
    let problems = problems?;
    let problems = match &compiled {
        Some(compiled) => compiled.remap(problems),
        None => problems,
    };
    Ok((problems, warnings.unwrap_or_default(), notes))
}

/// A problem at a line of a compiled file, or naming a compiled step
/// (`pipeline 'p': node 'n': …`), placed where the author wrote it.
fn remap(lines: &decyra_authoring::Lines, mut problem: Value) -> Value {
    let file = problem
        .get("file")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let line = problem.get("line").and_then(Value::as_u64);
    let message = problem
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let found = match (&file, line) {
        (Some(file), Some(line)) => usize::try_from(line)
            .ok()
            .and_then(|l| lines.locate(file, l)),
        _ => named_step(&message).and_then(|(pipeline, node)| lines.step(pipeline, node)),
    };
    let Some(src) = found else {
        return problem;
    };
    // A formula of a library set: its entry, called from the step.
    let entry = named_step(&message)
        .and_then(|(pipeline, node)| lines.formula_entry(pipeline, node, &message));
    if let Some((number, entry)) = entry {
        let (called, line, column, _) = src.shown();
        problem["entry"] = number.into();
        problem["calledFrom"] = serde_json::json!({"file": called, "line": line, "column": column});
        place(&mut problem, entry, message);
        return problem;
    }
    let message = match (file, line) {
        (Some(file), Some(line)) => format!("{message} (compiled {file}:{line})"),
        _ => message,
    };
    place(&mut problem, src, message);
    problem
}

/// Puts `problem` at `src` with `message`: in an included file, there,
/// naming the `include` it came from.
fn place(problem: &mut Value, src: &decyra_authoring::Src, message: String) {
    let (at, line, column, from) = src.shown();
    problem["message"] = match from {
        Some(from) => format!("{message} (included from {from})"),
        None => message,
    }
    .into();
    problem["file"] = at.into();
    problem["line"] = line.into();
    problem["column"] = column.into();
}

/// A problem in the test pipeline of a shared resource no stream of the
/// server uses: the server only loads it, so its folder belongs only in
/// `shared:` of the servers that use it.
fn hinted(shared_unused: &std::collections::BTreeSet<String>, mut problem: Value) -> Value {
    let message = problem["message"].as_str().unwrap_or_default();
    let unused = named_step(message).is_some_and(|(pipeline, _)| shared_unused.contains(pipeline));
    if unused {
        problem["message"] = format!(
            "{message} — the resource is used by no stream of this server: list its shared folder only in `shared:` of the servers that use it"
        )
        .into();
    }
    problem
}

/// `pipeline '<p>': node '<n>'` at the start of a compile problem.
fn named_step(message: &str) -> Option<(&str, &str)> {
    let rest = message.strip_prefix("pipeline '")?;
    let (pipeline, rest) = rest.split_once("': node '")?;
    let (node, _) = rest.split_once('\'')?;
    Some((pipeline, node))
}

/// `decyra compile <out> [--role <role>]`: the bundle of the solution at
/// `DECYRA_BUNDLE` into the new folder `out`.
pub fn compile_command(source: &Path, args: &[String]) -> Result<()> {
    let (out, role) = match args {
        [out] => (out, None),
        [out, flag, role] if flag == "--role" => (out, Some(role.as_str())),
        _ => bail!("usage: decyra compile <out> [--role <role>]"),
    };
    let out = Path::new(out);
    if out.exists() && std::fs::read_dir(out)?.next().is_some() {
        bail!("{} is not empty", out.display());
    }
    let compiled = decyra_authoring::compile(source, role)
        .map_err(|diagnostics| decyra_model::LoadError { diagnostics })?;
    decyra_authoring::write(source, &compiled, out)?;
    let generated = compiled.files.len();
    println!(
        "{generated} files generated, {} copied into {}",
        compiled.copies.len(),
        out.display()
    );
    Ok(())
}

/// `decyra model [<stream>]`: the overview, or one stream's model, as JSON.
pub fn model_command(source: &Path, args: &[String]) -> Result<()> {
    let model = match args.first() {
        None => overview(source),
        Some(name) => {
            decyra_authoring::stream_model(source, name).map(|found| found.unwrap_or(Value::Null))
        }
    };
    let model = model.map_err(|diagnostics| decyra_model::LoadError { diagnostics })?;
    if model.is_null() {
        bail!("no stream '{}'", args[0]);
    }
    println!("{model:#}");
    Ok(())
}

/// The overview of the solution or project at `dir`; a project's also warns
/// for functions of shared libraries no server calls.
pub fn overview(dir: &Path) -> Result<Value, Vec<decyra_model::Diagnostic>> {
    let found = decyra_authoring::overview(dir)?;
    #[cfg(feature = "formula")]
    if !decyra_authoring::is_authoring(dir) {
        return Ok(crate::glossary::with_shared_functions(dir)(found));
    }
    Ok(found)
}
